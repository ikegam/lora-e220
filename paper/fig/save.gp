set terminal pdfcairo size 4.1cm,4.4cm font "Noto Sans CJK JP,6"
set ylabel "往復時間の中央値 [s]"
set yrange [0:2.3]; set xrange [-0.6:3.6]
set style data histograms; set style histogram clustered gap 1
set style fill solid 0.8
set key top left horizontal
f = "../data/save.tsv"
plot f using 2:xtic(1) lc rgb orange title "なし", "" using 3 lc rgb blue title "あり", \
     "" using ($0-0.18):($2+0.07):(sprintf("%.2f",$2)) with labels font ",5" notitle, \
     "" using ($0+0.2):($3+0.07):(sprintf("%.2f",$3)) with labels font ",5" notitle
