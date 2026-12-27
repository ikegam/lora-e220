set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set xlabel "家からの距離 [m]"
set ylabel "受信率 [%]"
set yrange [0:120]; set ytics 0,25,100; set xrange [0:360]
set xtics 100
set key top right noreverse Right
f = "../data/walk.tsv"
x(d) = d + 25
plot f using (strcol(1) eq "out"?x($2):1/0):(100.*$4/$3) with linespoints pt 7 ps 0.5 lw 1.5 lc rgb blue title "行き", \
     f using (strcol(1) eq "back"?x($2):1/0):(100.*$4/$3) with linespoints pt 6 ps 0.5 lw 1.5 lc rgb orange title "帰り"
