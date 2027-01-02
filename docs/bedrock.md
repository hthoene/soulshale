# Resource packs for Bedrock players

Soulshale can send your own resource packs to Bedrock players when they join. Java players do not get
these packs, they use `resource-pack` in `server.properties`. Soulshale does not convert Java packs.

## Add packs

1. Create a folder in your server folder, for example `bedrock-packs`.
2. Put your packs into it, as `.mcpack` or `.zip` files. `manifest.json` must be at the top of the
   archive, not in a folder inside it.
3. Name the folder in `soulshale.toml`:

   ```toml
   [bedrock]
   enabled = true
   resource-packs = "bedrock-packs"
   ```

4. Restart the server. The log names each pack it uses. A pack it cannot use is left out, and the log
   says why.

Players are asked whether they want the packs. To let only players join who take them, also set
`require-resource-packs = true`.

## Good to know

- **Several packs:** they are used in the order of their file names. If two packs change the same
  texture, the first one wins. Names like `1-ui.mcpack` and `2-blocks.mcpack` make the order clear.
- **A new version of a pack:** raise the version in its `manifest.json`, or players keep the old one
  that their game has saved. Replace the file and restart the server. Until then the changed pack is
  not sent.
- **Limits:** a pack can have up to 128 MiB, and up to 128 packs are used. Encrypted packs from the
  Marketplace do not work.
- **Speed:** a player gets up to 2 MiB per second, all players together up to 4 MiB per second. So a
  download does not slow down those who play. Each player downloads a version of a pack only once.

## Skins and capes

- Bedrock players see the skins and capes of Java players. A cape that a Java player has switched off in
  the skin settings stays hidden.
- Java players do not see the skins of Bedrock players, they see a default skin. A plugin such as
  SkinsRestorer can give a Bedrock player a skin that Java players see.

All settings are in the [configuration reference](configuration.md#bedrock).
