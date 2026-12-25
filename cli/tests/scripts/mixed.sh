# a mixed bag
printf '%s\n' "${BASH_VERSINFO[0]}"; echo ${BASH_VERSION%%.*}; ((SECONDS < 60)) && echo young; [[ $EPOCHSECONDS -gt 1700000000 ]] && echo epoch; echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL; (echo $BASH_SUBSHELL)); echo $LINENO
f() { echo ${FUNCNAME[0]} ${BASH_LINENO[0]} $LINENO; }
f
log() { local level=$1; shift; printf '[%s] %s\n' "$level" "$*"; }; log INFO "a b" c
declare -A cfg; while IFS='=' read -r k v; do cfg["$k"]="$v"; done <<'C'
a=1
b=x=y
C
for k in a b; do echo "$k -> ${cfg[$k]}"; done
arr=(); arr+=("x y"); arr+=(z); (IFS='|'; echo "${arr[*]}"); echo "${#arr[*]}"
IFS=$'\n' read -r -d '' -a L < <(printf 'one\ntwo x\n\0'); echo "${#L[@]} ${L[1]}"
s="hello"; for ((i=0;i<${#s};i++)); do c=${s:$i:1}; case $c in [aeiou]) v+=$c;; *) k2+=$c;; esac; done; echo $v $k2
cat() { while IFS= read -r l; do echo "$l"; done; }; echo "$(cat <<E
heredoc in sub $s
E
)"
t="a,b,c"; echo "${t//,/$'\n'}"; IFS=, read -r x y z <<< "$t"; echo $z$y$x; echo "${t%%,*}|${t#*,}"
[[ "x.y" == *.* && ! "xy" == *.* ]] && echo dots; [[ 5 -lt 10 && "5" > "10" ]] && echo cmp
if [[ $s =~ ^h(.*)o$ ]]; then echo "${BASH_REMATCH[1]}"; fi; [[ "a1b22" =~ [0-9]+ ]] && echo $BASH_REMATCH; [[ "key: val" =~ ^([a-z]+):\ *(.*)$ ]] && echo "${BASH_REMATCH[2]}"
r='^([^=]+)=(.*)$'; [[ "a=b=c" =~ $r ]] && echo "${BASH_REMATCH[1]}|${BASH_REMATCH[2]}"; [[ $'a\nb' =~ a.b ]] && echo nl; [[ abc =~ (x)? ]] && echo "[${BASH_REMATCH[0]}]" ${#BASH_REMATCH[@]}; [[ "a+b" =~ a\+b ]] && echo plus; [[ ab =~ ^(a|ab)$ ]] && echo ${BASH_REMATCH[1]}; [[ aab =~ a{2}b ]] && echo rep; [[ 'a.b' =~ ^[a-z.]+$ ]] && echo cls; [[ 'a-b' =~ ^[-a-z]+$ ]] && echo dash; [[ 'a\b' =~ \\ ]] && echo bs
printf -v pad '%*s' 5 ''; echo "[${pad// /-}]"; printf '%-10s|%5s|\n' ab cd; printf '%s=%d\n' a 1 b 2; printf "%b" 'x\ny\n'; printf '%q %q %q %q\n' '' 'a$b' $'x\ny' 'a~b'; printf '%s\n' "a\\b" 'a\nb'; printf 'a%%b\n'; printf '%x\n' -1; printf '%5.1f|%-7.2e|%G\n' 3.14159 1234.5 1e-10; printf '%s %s\n' one; printf '%05d|%+.2f|%5s|%.3s\n' -42 1 abcdefg abcdefg; printf '%d%%\n' 50; printf '\\n\x41\n'
x=10; ((x+=5, x*=2)); echo $x; echo $((x > 20 ? 1 : 0)) $((x & 1)) $((x**2 % 7)); ((x == 30)) && echo eq; echo $(( (x+1)/2 )) $((x/4*4)) $((-x)) $((x<<1|1)); a[3]=4; ((a[3]++)); echo ${a[3]} $((a[3]*2)) $((${a[3]}+1)); i=0; a[i++]=q; echo $i ${a[0]}; echo $((i=5, i--)) $i $((i--+--i)) $i
declare -p x a; declare -xr EX=1; declare -p EX; declare -a em=(); declare -p em; declare un; declare -p un; v=$'t\tn'; declare -p v; v="it's"; declare -p v; v='a"b$c`d\e'; declare -p v; f() { local z=1; declare -p z; }; f; export EX2; declare -p EX2
set -- -a 1 --long=v -- rest; while [ $# -gt 0 ]; do case "$1" in -a) echo "a=$2"; shift 2;; --long=*) echo "long=${1#*=}"; shift;; --) shift; break;; *) echo "?"; shift;; esac; done; echo "rest=$*"
echo {1..3} | { read -a n; echo $((n[0]+n[1]+n[2])); }; echo "a:b:c" | (IFS=: read x y; echo "$y"); printf 'a b\n' | while read x y; do echo "$y"; done
trap - EXIT; set | { while read -r l; do [[ $l == s=* ]] && echo "$l"; done; }; x=$(set -o | { read a b; echo $a $b; }); echo $x; shopt -s extglob; shopt extglob; shopt -p nullglob; shopt -q nullglob; echo $?; set -o noglob; echo *; set +o noglob; set -o | { while read a b; do [ $a = errexit ] && echo $b; done; }
echo ${x@a} ${cfg@a} ${arr[@]@Q} "${arr[@]@A}"; i=5; declare -i i; echo ${i@a}; echo ${!cfg[@]} | { read -a k; echo ${#k[@]}; }; w=a.b.c; IFS=.; set -- $w; echo $# $3; unset IFS
let x=1+1; echo $x; let "x += 1" 'y = x * 2'; echo $x $y; echo $(( x == 3 && y == 6 )); echo $((010)) $((0xff)) $((3#12)) $((1e2)) 2>/dev/null; echo after
mapfile -t A < <(echo a; echo; echo b); echo ${#A[@]} "${A[@]@Q}"; printf '%s,' "${A[@]}"; echo; exec 3< <(echo x; echo y); while read -u 3 l; do echo "u$l"; done; exec 3<&-; read -r -n1 c <<< xyz; echo $c; read -rs p <<< pw; echo $p; echo a b | { read -r a; echo "$a"; }; read -p prompt x <<< v; echo $x
