set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set xlabel "家からの距離 [m]"
set ylabel "RSSI [dBm] (未校正)"
set xrange [0:360]; set yrange [-150:-40]
set xtics 100
set key top right noreverse Right
f = "../data/rssi.tsv"
set arrow from 0,-112 to 360,-112 nohead dt 2 lc rgb gray
set label "環境ノイズ" at 345,-108 right tc rgb "#555555" font ",6"
plot f using (strcol(1) eq "out"?$2:1/0):3 with points pt 7 ps 0.35 lc rgb blue title "行き", \
     f using (strcol(1) eq "back"?$2:1/0):3 with points pt 6 ps 0.35 lc rgb orange title "帰り"
