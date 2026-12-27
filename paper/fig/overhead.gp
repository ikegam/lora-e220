set xlabel "UDPのデータ長 [バイト]"
set ylabel "電波の時間 (計算値) [ms]"
set xrange [0:150]; set yrange [0:1450]
f = "../data/overhead.tsv"
plot f using 1:2 with steps lw 1.5 lc rgb orange title "LI (IPパケットをそのまま運ぶ)", \
     f using 1:3 with steps lw 1.5 lc rgb blue title "LC (ヘッダーを省く)"
