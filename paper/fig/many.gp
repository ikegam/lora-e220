set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set ylabel "届いた数 (各局12個)"
set yrange [0:16]; set xrange [-0.6:2.6]
set style data histograms; set style histogram clustered gap 1
set style fill solid 0.8
set key top left horizontal
f = "../data/many.tsv"
plot f using 2:xtic(1) lc rgb blue title "2番", "" using 3 lc rgb orange title "3番", "" using 4 lc rgb green title "4番"
