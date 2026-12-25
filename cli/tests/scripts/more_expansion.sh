echo a; echo ${(x)y}; echo same
echo next $?
set -- a b c; echo "${@}" "${#}" "$#" "${1}${2}" "$10" "${10}" "${@:0:1}" | { read a b; echo $a; }
x=abc; echo "${x:0:1}${x:1}" ${x:0:-1} "${x: -1}" "${x:3}" "[${x:4}]" ${x:$((${#x}-1))}
IFS=:; v='a:b::c:'; printf '<%s>' $v; echo; printf '<%s>' "$v"; echo; v=':a'; printf '<%s>' $v; echo; v='a: b'; printf '<%s>' $v; echo; IFS=' :'; v=' a : b  c:: d '; printf '<%s>' $v; echo; IFS=; v='a b'; printf '<%s>' $v; echo; unset IFS
set -- "a b" c; IFS=-; echo "$*" "${*}"; echo $*; x="$*"; echo "$x"; x=$*; echo "$x"; x=$@; echo "$x"; unset IFS; x="$@"; echo "$x"
set -- '' a ''; printf '<%s>' $@; echo; printf '<%s>' "$@"; echo; printf '<%s>' $*; echo; printf '<%s>' "$*"; echo; set -- ; printf '<%s>' x"$*"y ""$@; echo; a=(); printf '<%s>' "${a[@]}"; echo; printf '<%s>' "${a[*]}"; echo; a=(''); printf '<%s>' "${a[@]}"; echo
e=; printf '<%s>' $e $e"" "" ${e:-} "${e:-}" ${e:+x} "${e:+x}"; echo; printf '<%s>' ${e:-"a b" c} "${e:-a "b  c" d}"; echo
x='$y'; y=2; echo $x "$x" ${x} \$y "\$y" '$y' "'$y'" '"$y"'; eval echo $x; z='`echo no`'; echo $z; echo "$(echo "$(echo '$y')")"
echo "$(printf 'a\n\n\n')|" "$(printf '\n\na')"; x=$(printf 'a b\nc'); echo $x; echo "$x"; for i in $(printf '1\n2 3'); do echo -n "$i,"; done; echo
echo `echo "a b"` "`echo "c d"`" `echo \\\\ \$HOMEX '\n'`; echo $(echo a; echo b) $( (echo sub) ) $((1)) $( : )x; echo "$( # comment with ' quote
echo ok )"
a=1 b=$((a+1)) c=${a}x; echo $a$b$c; x=$a$b; x=a" "b; echo "$x"; x=$'a\tb'; echo "$x"; x=*; echo "$x"; x="*"; [ "$x" = '*' ] && echo star
declare -A h=([a]=1); k=a; echo ${h[$k]} ${h["a"]} ${h[a]:-no} ${h[b]:-no} ${#h[a]} ${h[a]/1/2}; i=0; b=(x y z); echo ${b[i]} ${b[$((i+1))]} ${b[-1]} ${b[i++]} $i ${b[@]:1} ${b[*]/y/Y} ${#b[1]}
n=b; echo ${!n} "${!n}"; r='b[1]'; echo ${!r}; r='b[@]'; echo "${!r}"; echo ${!b[@]}; p=(1 2); declare -n q=p; echo ${q[1]} ${#q[@]}; q+=(3); echo ${p[@]}; for v in "${q[@]}"; do echo -n $v; done; echo
x=aXbXc; echo ${x%X*} ${x%%X*} ${x#*X} ${x##*X} ${x//X} ${x/X/-} ${x//X/--} ${x/[XY]/z} ${x//[!X]/.} ${x/%c/C} ${x/#a/A}; y='a/b'; echo ${x//X/$y} ${y%/*} ${y##*/} ${x//X/\/}
path=/usr/lib/x.so.1; echo ${path##*/} ${path%/*} ${path%.*} "${path//[^\/]/}" "${path//\//:}"; f='my file.txt'; echo "${f// /_}" "${f%.*}" "${f##*.}"
str='  lead trail  '; t=${str#"${str%%[![:space:]]*}"}; echo "[${t%"${t##*[![:space:]]}"}]"; echo ${#str}; echo "${str@Q}"; u=ab; echo "${u^}" "${u^b}" ${u^^b}
echo ${x:+"yes $x"} "${x:+"yes $x"}" ${nope:+no} "${nope+no}" ${nope-"$x"} ${nope:-${x:0:1}} ${nope:-$(echo cmd)} ${nope:-$((1+1))} "${nope:-a\"b}" "${nope:-\$x}" ${nope:-\*}
echo "${#nope}" ${#x} "$((${#x} + 1))" "a${x}b" "a$x""b" 'a'$x'b' "a"$x; echo "${x}"'"'"${x}" "\`" "\\\"" "\n" '\n' "a\zb" \z
echo "tab	in" "new
line" | { while IFS= read -r l; do echo "[$l]"; done; }
cat() { while IFS= read -r l; do echo "$l"; done; }; cat <<X
a "q" 'r' \$x \\ \" $x ${x} $(echo "z") `echo y` ${x:+"i"} ${x:-'i'} $((1+
1)) a\
b
X
cat <<"X"
$x \
y
X
f() { echo "$FUNCNAME $# $@"; }; f; f "" ""; f a "b c"; f() { echo ${1:-d} "${2-e}"; }; f "" ""; f
echo {1..3}{a,b} {a,b}.{c,d} x{1..2}y{3..4}z {"a b",c} {$x,y} '{a,b}' "{a,b}" \{a,b} {a,b\,c} {a} {} {,a} {a,}b {1..a} {A..C} {3..1} {10..8} {1..6..2} {c..a} {-1..1} {001..3}
a='1 2 3'; b=($a); echo ${#b[@]}; b=("$a"); echo ${#b[@]}; b=($a "$a"); echo ${#b[@]}; b=([5]=x y); echo ${!b[@]}; b[1]=o; echo "${b[@]}"; unset b[5]; echo ${!b[@]}; b=("${b[@]/#/pre-}"); echo "${b[@]}"
