# Where the station at home was. A sketch, not to scale: no address
# and no room number, because the figures show distances from here.
set terminal pdfcairo size 4.6cm,3.0cm font "Noto Sans CJK JP,5"
unset border; unset tics; unset grid; unset key
set size ratio -1
set xrange [0:760]; set yrange [0:610]
box(n,a,b,c,d,col) = sprintf("set object %d rect from %d,%d to %d,%d fc rgb '%s' fs solid 1 border rgb '#444444' lw 1.5", n,a,b,c,d,col)
eval box(1,8,432,208,583,"#fbf7ea")
eval box(2,208,383,359,583,"#fbf7ea")
eval box(3,8,282,158,432,"#eeeeee")
eval box(4,208,332,359,383,"#eeeeee")
set object 5 polygon from 158,432 to 208,432 to 208,332 to 359,332 to 359,282 to 158,282 to 158,432 fc rgb "#ffffff" fs solid 1 border rgb "#444444" lw 1.5
set object 6 polygon from 8,282 to 307,282 to 307,163 to 359,163 to 359,16 to 208,16 to 208,70 to 8,70 to 8,282 fc rgb "#fbf7ea" fs solid 1 border rgb "#444444" lw 1.5
eval box(7,307,163,359,282,"#dddddd")
eval box(8,8,22,208,70,"#ffffff")
set arrow from 208,163 to 307,163 nohead lc rgb "#444444" lw 1.5 front
set label "洋室" at 108,508 center front
set label "洋室" at 283,500 center front
set label "水回りなど" at 83,357 center front
set label "廊下" at 212,307 center front
set label "台所" at 258,222 center front
set label "階段" at 333,222 center front
set label "LDK" at 108,176 center front
set label "バルコニー" at 108,46 center front
set style line 1 lc rgb blue lw 3
set arrow from 62,70 to 188,70 nohead ls 1 front
set arrow from 62,583 to 155,583 nohead ls 1 front
set arrow from 213,583 to 314,583 nohead ls 1 front
set arrow from 8,148 to 8,181 nohead ls 1 front
set arrow from 247,16 to 276,16 nohead ls 1 front
set arrow from 284,16 to 312,16 nohead ls 1 front
set label "" at 40,100 point pt 7 ps 0.5 lc rgb orange front
set label "" at 230,491 point pt 5 ps 0.45 lc rgb "#444444" front
set label "" at 425,430 point pt 7 ps 0.5 lc rgb orange
set label "ビーコンの局" at 450,430
set label "" at 425,370 point pt 5 ps 0.45 lc rgb "#444444"
set label "開発用の机" at 450,370
set arrow from 410,310 to 440,310 nohead ls 1
set label "窓" at 450,310
plot NaN
