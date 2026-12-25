HOME=/h; x='a  b'; y="c d"
echo $x "$x" '$x' "\$x" \$x "a\"b" 'it'\''s' "a\nb" a\ b "\\"
echo "nested $(echo "inner $(echo "deep  $x")")" `echo back\`echo tick\``
echo $'tab\there' $'\x41\101\u00e9' $'don\'t' $'a\\b' "$'no'" $"loc"
echo "" '' a"b"'c'd "" end
echo "line1
line2" 'line3
line4'
echo a\
b "c\
d"
echo # comment
echo a#b "#c" \#d # comment
printf '[%s]' "" $nothing "$nothing" a; echo
printf '[%s]' $x"$x"$x; echo
e=; printf '[%s]' $e"" "$e"$e a$e; echo
echo {a,b}"{c,d}" "$(echo ')')" $(echo "a)b") $(case x in x) echo case;; esac)
echo "${x}" "${x:-"in quotes"}" "${nope:-"a  b"}" ${nope:-"a  b"} ${nope:-a  b} "${nope:-'q'}" ${nope:-'q  r'}
echo "a${nope}b" $([ ~+/x = "$PWD/x" ] && echo same) "~" '~' a~ y=~/z x=~ '~'/a
echo é "${#x}" ñandú | { read a b; echo "$b|$a"; }
