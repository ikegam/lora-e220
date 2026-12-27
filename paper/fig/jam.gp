set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set bmargin 4
set xtics font ",5"
set ylabel "重なったときに届いた割合 [%]"
set yrange [0:118]; set xrange [-0.6:2.6]
set style fill solid 0.8; set boxwidth 0.5
unset key
plot "../data/jam.tsv" using 0:(100.*$2/$3):xtic(1) with boxes lc rgb blue, \
     "" using 0:(100.*$2/$3+7):(sprintf("%d/%d",$2,$3)) with labels
