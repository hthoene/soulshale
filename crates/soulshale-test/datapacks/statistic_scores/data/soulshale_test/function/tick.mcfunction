execute as @a[scores={mined=1..}] run function soulshale_test:mined
execute if score alex died matches 1.. run scoreboard players add alex seen_dead 1
