set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set xlabel "家からの距離 [m]"
set ylabel "割合 [%]"
set yrange [0:125]; set ytics 0,25,100; set xrange [0:400]
set xtics 100
set key top right noreverse Right
f = "../data/window.tsv"
plot f using ($1+25):(100.*$3/$2) with linespoints pt 7 ps 0.5 lw 1.5 lc rgb blue title "家の窓際で受信", \
     f using ($1+25):(100.*$4/$2) with linespoints pt 6 ps 0.5 lw 1.5 lc rgb orange title "往復成功", \
     f using ($1+25):(100.*$3/$2+8):(sprintf("%d",$2)) with labels font ",6" tc rgb gray notitle
