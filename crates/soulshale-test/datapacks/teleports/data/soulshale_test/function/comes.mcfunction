execute as steve at @s run setblock ~2 ~ ~-1 minecraft:air
execute in minecraft:overworld run tp steve 8.5 -60.0 8.5
execute as steve at @s if dimension minecraft:overworld run setblock ~-1 ~ ~ minecraft:gold_block
execute as steve at @s if dimension minecraft:the_nether run setblock ~-1 ~ ~ minecraft:iron_block
