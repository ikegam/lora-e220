set terminal pdfcairo size 4.25cm,4.2cm font "Noto Sans CJK JP,6"
set xlabel "送った数に対する受信率"
set ylabel "60分で受かる確率 (計算値) [%]"
set logscale x; set xrange [0.0001:0.02]; set yrange [0:105]
set xtics ("1/10000" 0.0001, "1/1000" 0.001, "1/100" 0.01)
n = 1800
set key bottom right noreverse Right
set samples 300
plot 100*(1-(1-x)**n) lw 1.5 lc rgb blue title "1個以上", \
     100*(1-(1-x)**n-n*x*(1-x)**(n-1)) lw 1.5 dt 2 lc rgb orange title "2個以上"
