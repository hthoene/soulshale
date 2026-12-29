// Copyright Hannes Thöne. Licensed under the Apache License, Version 2.0.
package dev.soulshale.extractor.golden;

import com.google.gson.JsonArray;
import com.google.gson.JsonElement;
import com.google.gson.JsonObject;
import com.google.gson.JsonParser;
import com.google.gson.JsonPrimitive;
import com.mojang.datafixers.util.Pair;
import com.mojang.serialization.Codec;
import com.mojang.serialization.DataResult;
import com.mojang.serialization.DynamicOps;
import com.mojang.serialization.JsonOps;
import com.mojang.serialization.MapLike;
import java.io.Reader;
import java.util.ArrayList;
import java.util.IdentityHashMap;
import java.util.LinkedHashMap;
import java.util.List;
import java.util.Map;
import java.util.TreeMap;
import java.util.TreeSet;
import java.util.stream.Stream;
import net.minecraft.core.RegistryAccess;
import net.minecraft.core.registries.BuiltInRegistries;
import net.minecraft.resources.DelegatingOps;
import net.minecraft.resources.FileToIdConverter;
import net.minecraft.resources.Identifier;
import net.minecraft.resources.RegistryDataLoader;
import net.minecraft.resources.RegistryOps;
import net.minecraft.server.WorldStem;
import net.minecraft.server.packs.repository.PackRepository;
import net.minecraft.server.packs.repository.ServerPacksSource;
import net.minecraft.server.packs.resources.Resource;
import net.minecraft.server.packs.resources.ResourceManager;

/**
 * Every field Vanilla's codecs ask for in world generation files.
 *
 * <p>Each file of the Vanilla pack, and each of {@link WorldgenFieldsExamples} for what no
 * Vanilla file uses, is decoded through {@link DynamicOps} that note which fields of which object
 * the codec asks for, present or not. {@code probes} lists each kind of object once: the entry it
 * is in, where, its {@code fields} whose value Vanilla refuses when it is nonsense (a reader that
 * accepts nonsense there does not read the field) and the {@code lenient} ones, where Vanilla goes
 * on with it. {@code accepted} lists the lenient fields by kind, {@code absent} those that no
 * example sets: what is inside them is unknown, so an object there needs an example.
 */
public final class WorldgenFieldsGoldens {
  private WorldgenFieldsGoldens() {}

  /** What no field of a world generation file can be. */
  private static final List<String> NONSENSE = List.of("[[[]]]", "\"soulshale: none\"");

  private static final JsonObject EXAMPLES =
      JsonParser.parseString(WorldgenFieldsExamples.JSON).getAsJsonObject();

  /** One JSON file of a registry. */
  private record Entry(String registry, String id, JsonElement json, Codec<?> codec) {
    boolean reads(JsonElement value, DynamicOps<JsonElement> ops) {
      try {
        return codec.parse(ops, value).result().isPresent();
      } catch (RuntimeException e) {
        return false;
      }
    }
  }

  /** An object of a file: its path and the kind of object around it. */
  private record Place(List<Object> path, String around) {}

  public static Map<String, JsonObject> extractFiles() throws Exception {
    PackRepository packs = ServerPacksSource.createVanillaTrustedRepository();
    packs.reload();
    WorldStem stem =
        ParityServer.loadStem(
            packs, 0, List.of(new ParityServer.Layer("minecraft:stone", 1)), "minecraft:plains");
    RegistryAccess access = stem.registries().compositeAccess();
    DynamicOps<JsonElement> plain = access.createSerializationContext(JsonOps.INSTANCE);

    TreeMap<String, JsonObject> probes = new TreeMap<>();
    TreeMap<String, TreeSet<String>> accepted = new TreeMap<>();
    TreeMap<String, TreeSet<String>> asked = new TreeMap<>();
    TreeMap<String, TreeSet<String>> present = new TreeMap<>();
    List<String> failures = new ArrayList<>();
    for (Entry entry : entries(stem.resourceManager())) {
      Recorder recorder = new Recorder();
      DataResult<?> read = entry.codec.parse(RegistryOps.create(recorder, access), entry.json);
      if (read.error().isPresent()) {
        failures.add(entry.registry + " " + entry.id + ": " + read.error().get() + " asked " + recorder.asked.values());
        continue;
      }
      IdentityHashMap<JsonElement, Place> places = new IdentityHashMap<>();
      place(entry.json, List.of(), entry.registry, recorder, places);
      recorder.asked.forEach((object, fields) -> {
        Place place = places.get(object);
        if (place == null) {
          return;
        }
        String own = kind(object, fields);
        asked.computeIfAbsent(own, k -> new TreeSet<>()).addAll(fields);
        fields.stream().filter(object::has)
            .forEach(f -> present.computeIfAbsent(own, k -> new TreeSet<>()).add(f));
        String key = place.around + " / " + own;
        if (probes.containsKey(key)) {
          return;
        }
        JsonArray refused = new JsonArray();
        JsonArray lenient = new JsonArray();
        for (String field : fields) {
          if (NONSENSE.stream().noneMatch(n -> entry.reads(with(entry.json, place.path, field, n), plain))) {
            refused.add(field);
          } else {
            lenient.add(field);
            accepted.computeIfAbsent(own, k -> new TreeSet<>()).add(field);
          }
        }
        JsonObject probe = new JsonObject();
        probe.addProperty("registry", entry.registry);
        probe.addProperty("id", entry.id);
        JsonArray at = new JsonArray();
        place.path.forEach(p -> at.add(p instanceof Integer i ? new JsonPrimitive(i) : new JsonPrimitive((String) p)));
        probe.add("at", at);
        probe.add("fields", refused);
        probe.add("lenient", lenient);
        probes.put(key, probe);
      });
    }

    if (!failures.isEmpty()) {
      throw new IllegalStateException(String.join("\n", failures));
    }

    JsonObject root = new JsonObject();
    JsonArray lines = new JsonArray();
    probes.values().forEach(lines::add);
    root.add("examples", EXAMPLES);
    root.add("probes", lines);
    root.add("accepted", list(accepted));
    asked.forEach((kind, fields) -> fields.removeAll(present.getOrDefault(kind, new TreeSet<>())));
    root.add("absent", list(asked));
    return Map.of("worldgen_fields", root);
  }

  private static JsonArray list(TreeMap<String, TreeSet<String>> fields) {
    JsonArray list = new JsonArray();
    fields.forEach((kind, names) -> {
      if (!names.isEmpty()) {
        list.add(kind + ": " + String.join(", ", names));
      }
    });
    return list;
  }

  /** The files of every world generation registry, small ones first, then the examples. */
  private static List<Entry> entries(ResourceManager resources) throws Exception {
    List<Entry> entries = new ArrayList<>();
    List<RegistryDataLoader.RegistryData<?>> registries =
        Stream.concat(RegistryDataLoader.WORLD_REGISTRIES.stream(), RegistryDataLoader.DIMENSION_REGISTRIES.stream())
            .filter(d -> d.key().identifier().getPath().matches("worldgen/.*|dimension|dimension_type"))
            .toList();
    for (RegistryDataLoader.RegistryData<?> data : registries) {
      String registry = data.key().identifier().toString();
      FileToIdConverter files = FileToIdConverter.registry(data.key());
      Map<String, Entry> bySize = new TreeMap<>();
      for (Map.Entry<Identifier, Resource> file : files.listMatchingResources(resources).entrySet()) {
        String id = files.fileToId(file.getKey()).toString();
        try (Reader reader = file.getValue().openAsReader()) {
          JsonElement json = JsonParser.parseReader(reader);
          bySize.put(String.format("%09d %s", json.toString().length(), id),
              new Entry(registry, id, json, data.elementCodec()));
        }
      }
      entries.addAll(bySize.values());
      JsonObject examples = EXAMPLES.getAsJsonObject(registry);
      if (examples != null) {
        examples.asMap().forEach((id, json) ->
            entries.add(new Entry(registry, "example:" + id, json, data.elementCodec())));
      }
    }
    return entries;
  }

  /** The kind of an object: the types it names and every field asked for. */
  private static String kind(JsonObject object, TreeSet<String> fields) {
    StringBuilder kind = new StringBuilder();
    for (String field : fields) {
      if (field.endsWith("type") && object.get(field) instanceof JsonPrimitive type) {
        Identifier id = Identifier.parse(type.getAsString());
        if (!BuiltInRegistries.ENTITY_TYPE.containsKey(id)) {
          kind.append(id.getPath()).append(' ');
        }
      }
    }
    return kind + fields.toString();
  }

  private static void place(
      JsonElement json,
      List<Object> path,
      String around,
      Recorder recorder,
      IdentityHashMap<JsonElement, Place> places) {
    if (json instanceof JsonArray array) {
      for (int i = 0; i < array.size(); i++) {
        place(array.get(i), with(path, i), around, recorder, places);
      }
    } else if (json instanceof JsonObject object) {
      places.put(object, new Place(path, around));
      TreeSet<String> fields = recorder.asked.get(object);
      String own = fields == null ? around : kind(object, fields);
      for (Map.Entry<String, JsonElement> e : object.entrySet()) {
        if (e.getKey().equals("properties")) {
          // Block state properties: the block's, not the format's.
          continue;
        }
        String inside = fields == null || !fields.contains(e.getKey()) ? own : own + "." + e.getKey();
        place(e.getValue(), with(path, e.getKey()), inside, recorder, places);
      }
    }
  }

  private static List<Object> with(List<Object> path, Object last) {
    List<Object> longer = new ArrayList<>(path);
    longer.add(last);
    return longer;
  }

  /** A copy of {@code json} with {@code value} in {@code field} of the object at {@code path}. */
  private static JsonElement with(JsonElement json, List<Object> path, String field, String value) {
    JsonElement copy = json.deepCopy();
    JsonElement at = copy;
    for (Object step : path) {
      at = step instanceof Integer i ? at.getAsJsonArray().get(i) : at.getAsJsonObject().get((String) step);
    }
    at.getAsJsonObject().add(field, JsonParser.parseString(value));
    return copy;
  }

  /** Notes the fields asked for by object. */
  private static final class Recorder extends DelegatingOps<JsonElement> {
    final Map<JsonObject, TreeSet<String>> asked = new IdentityHashMap<>();

    Recorder() {
      super(JsonOps.INSTANCE);
    }

    @Override
    public DataResult<MapLike<JsonElement>> getMap(JsonElement input) {
      return super.getMap(input).map(map -> new MapLike<>() {
        @Override
        public JsonElement get(JsonElement key) {
          return get(key.getAsString());
        }

        @Override
        public JsonElement get(String key) {
          asked.computeIfAbsent(input.getAsJsonObject(), k -> new TreeSet<>()).add(key);
          return map.get(key);
        }

        @Override
        public Stream<Pair<JsonElement, JsonElement>> entries() {
          return map.entries();
        }
      });
    }
  }
}
