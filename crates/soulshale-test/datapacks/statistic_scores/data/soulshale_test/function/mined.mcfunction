scoreboard players add @s seen 1
execute if entity @e[type=minecraft:item,nbt={Age:0s}] run scoreboard players add @s fresh 1
scoreboard players reset @s mined
damage @s 1
execute if score @s hurt matches 10.. run scoreboard players add @s hurt_seen 1
scoreboard objectives add late minecraft.custom:minecraft.damage_taken
damage @s 3
