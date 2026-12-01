UPDATE player_count_snapshots
SET players_online = GREATEST(players_online, 0),
    players_max = GREATEST(players_max, 0)
WHERE players_online < 0 OR players_max < 0;
