echo one > f; echo two >> f; read a < f; echo $a; { read a; read b; } < f; echo $a $b; echo "$(<f)"
{ echo out; echo err >&2; } > o 2> e; echo "$(<o)" "$(<e)"; { echo out; echo err >&2; } > b 2>&1; echo "$(<b)"; { echo out; echo err >&2; } &> b2; echo "$(<b2)"
{ echo out; echo err >&2; } 2>&1 > o2 | { read l; echo "piped $l"; }; echo "$(<o2)"; echo more &>> b2; echo "$(<b2)"
cat() { local l; while IFS= read -r l || [ -n "$l" ]; do printf '%s\n' "$l"; done; }
cat <<EOT
var $a $((1+1)) $(echo sub) \$esc \\ "quotes" 'single'
	tab
EOT
cat <<'EOT'
raw $a $((1+1)) \$x \\
EOT
cat <<-EOT
	stripped $a
		both
	EOT
cat <<A; cat <<B
first
A
second
B
cat <<< "here $a string"; cat <<< $a; read x y <<< "p q r"; echo "$y"
exec 3> three; echo to3 >&3; echo again >&3; exec 3>&-; cat < three; exec 4< three; read l <&4; echo $l; read l <&4; echo $l; exec 4<&-
(echo closed >&3) 2>/dev/null; echo $?; echo x > /nonexistent/f 2>/dev/null; echo $?; cat < missing 2>/dev/null; echo $?
exec {fd}> dyn; echo via >&$fd; exec {fd}>&-; cat < dyn; echo hidden > /dev/null; echo err 2>/dev/null >&2; echo shown >/dev/stdout
set -C; echo first > nc; echo second > nc 2>/dev/null; echo $?; echo third >| nc; cat < nc; set +C
> empty; [ -s empty ] || echo empty; [ -e empty ] && echo exists; x=$(echo err >&2) 2>/dev/null; echo "[$x]"
f() { echo in f; echo e >&2; } 2>/dev/null; f; echo a | cat | cat; echo a b c | { read x y; echo $y; }
echo swap 3>&1 1>&2 2>&3 2>/dev/null; { echo A >&3; } 3>&1; cat < <(echo psub); cat < <(echo l1; echo l2) | { read x; read y; echo $y$x; }
n=0; while read l; do ((n++)); done < <(printf 'a\nb\nc\n'); echo $n
echo rw > rw; exec 5<> rw; read l <&5; echo $l; echo add >&5; exec 5>&-; cat < rw; echo x 2>/dev/null >&-; echo $?
i=0; while read l; do echo "$l"; read m <<< inner; echo $m; done <<E
1
2
E
cat <<E | { read a; read b; echo "$b $a"; }
p1
p2
E
v=$(cat <<E
in sub ) paren
E
); echo "$v"
printf 'no newline' > nn; read l < nn; echo "$? $l"; while read l || [ -n "$l" ]; do echo "got $l"; done < nn
