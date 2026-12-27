set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set xlabel "データ長 [バイト]"
set ylabel "書き込みから受信まで [ms]"
set xrange [0:34]; set yrange [100:640]
set key top left
m = "../data/model.tsv"
s = "../data/stairs.tsv"
plot m using ($1==9?$2-0.5:1/0):4 with steps lc rgb gray dt 2 title "LDROなし", \
     m using ($1==7?$2-0.5:1/0):4 with steps lc rgb gray dt 2 notitle, \
     m using ($1==9?$2-0.5:1/0):3 with steps lw 0.7 lc rgb "black" title "LDROあり", \
     m using ($1==7?$2-0.5:1/0):3 with steps lw 0.7 lc rgb "black" notitle, \
     s using ($4==9?($1+$2)/2:1/0):3:(($2-$1)/2) with xerrorbars pt 7 ps 0.15 lc rgb orange title "測定 SF9", \
     s using ($4==7?($1+$2)/2:1/0):3:(($2-$1)/2) with xerrorbars pt 5 ps 0.15 lc rgb blue title "測定 SF7"
