# Where the station at home was. A sketch, not to scale: no address
# and no room number, because the figures show distances from here.
set terminal pdfcairo size 8.2cm,4.0cm font "Noto Sans CJK JP,7"
unset border; unset tics; unset grid; unset key
set size ratio -1
set xrange [0:760]; set yrange [0:610]
box(n,a,b,c,d,col) = sprintf("set object %d rect from %d,%d to %d,%d fc rgb '%s' fs solid 1 border rgb '#444444' lw 1.5", n,a,b,c,d,col)
eval box(1,8,450,215,605,"#fbf7ea")
eval box(2,215,395,375,605,"#fbf7ea")
eval box(3,8,285,165,450,"#eeeeee")
eval box(4,165,285,375,450,"#ffffff")
eval box(5,215,335,375,395,"#eeeeee")
eval box(6,8,75,375,285,"#fbf7ea")
eval box(7,8,15,215,75,"#ffffff")
set object 2 front; set object 5 front
set label "洋室" at 90,540 center front
set label "洋室" at 305,540 center front
set label "水回りなど" at 86,368 center front
set label "廊下、階段" at 270,310 center front
set label "LDK" at 240,200 center front
set label "バルコニー" at 112,45 center front
set style line 1 lc rgb blue lw 5
set arrow from 50,75 to 200,75 nohead ls 1 front
set arrow from 55,605 to 165,605 nohead ls 1 front
set arrow from 250,605 to 345,605 nohead ls 1 front
set label "" at 40,105 point pt 7 ps 0.9 lc rgb orange front
set label "" at 235,425 point pt 5 ps 0.8 lc rgb "#444444" front
set label "" at 425,430 point pt 7 ps 0.9 lc rgb orange
set label "ビーコンを送信した局" at 450,430
set label "" at 425,370 point pt 5 ps 0.8 lc rgb "#444444"
set label "普段の開発に使う机" at 450,370
set arrow from 410,310 to 440,310 nohead ls 1
set label "窓" at 450,310
set arrow from 430,215 to 520,215 lc rgb "#222222" lw 1.5
set label "北" at 535,215
plot NaN
