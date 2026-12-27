set xlabel "データ長 [バイト]"
set ylabel "書き込みから受信まで [ms]"
set xrange [0:34]; set yrange [100:560]
set key top left
m = "../data/model.tsv"
s = "../data/stairs.tsv"
plot m using ($1==9?$2-0.5:1/0):4 with steps lc rgb gray dt 2 title "計算 (LDROなし)", \
     m using ($1==7?$2-0.5:1/0):4 with steps lc rgb gray dt 2 notitle, \
     m using ($1==9?$2-0.5:1/0):3 with steps lc rgb "black" title "計算 (LDROあり)", \
     m using ($1==7?$2-0.5:1/0):3 with steps lc rgb "black" notitle, \
     s using ($4==9?($1+$2)/2:1/0):3:(($2-$1)/2) with xerrorbars pt 7 ps 0.4 lc rgb orange title "測定 SF9", \
     s using ($4==7?($1+$2)/2:1/0):3:(($2-$1)/2) with xerrorbars pt 5 ps 0.4 lc rgb blue title "測定 SF7"
