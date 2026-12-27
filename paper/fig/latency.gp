set terminal pdfcairo size 8.2cm,4.4cm font "Noto Sans CJK JP,8"
set xlabel "往復時間 [s]"
set xrange [0:9.5]; set yrange [-0.6:4.6] reverse
unset key; unset grid; set grid xtics lc rgb "#dddddd" lt 1
set style fill solid 0.8
f = "../data/latency.tsv"
lab(a,b) = a==b ? sprintf("%.2f",a) : sprintf("%.1f〜%.1f",a,b)
plot f using (($2+$3)/4):0:(($2+$3)/4):(0.3):ytic(1) with boxxyerror lc rgb blue, \
     f using ($3+0.15):0:(lab($2,$3)) with labels left
