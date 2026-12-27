set xlabel "前のパケットの終わり (計算値) から次を書き込むまで [ms]"
set ylabel "届いた数 (各3回)"
set yrange [0:3.6]; set ytics 1
set xrange [-0.6:7.6]
set style fill solid 0.8; set boxwidth 0.6
unset key
plot "../data/turn.tsv" using 0:2:($1==0?0xd55e00:0x0072b2):xtic(1) with boxes lc rgb variable
