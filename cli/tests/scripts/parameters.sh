f=path/to/file.tar.gz
echo ${f#*/} ${f##*/} ${f%.*} ${f%%.*} ${f/to/TO} ${f//a/A} ${f/#path/P} ${f/%gz/xz} ${f/t?/X} ${f//[aeiou]}
echo ${#f} ${f:5} ${f:5:2} ${f: -2} ${f:0:-3} ${f:(-6):3} "${f:100}|" ${f:1+1:2*2}
echo ${u-unset} ${u:-empty} ${u+set} ${f+set} ${f:+set}; e=; echo "${e-unset}|${e:-empty}|${e+set}|${e:+set}|"
echo ${u:=assigned} $u; echo ${v=x y} "$v"
s='hello world'; echo ${s^} ${s^^} ${s^^[lo]} "${s^^o}"; t='HELLO World'; echo ${t,} ${t,,} ${t,,[L]}
echo ${s@U} ${s@u} ${t@L} ${s@Q} "${s@Q}"
r=s; echo ${!r} ${!r^^} "${!r:0:5}"
pre_a=1 pre_b=2; echo ${!pre_*} "${!pre_@}"
set -- one 'two  three' four; echo $# $1 "$2" ${3} ${@:2} "${@:2:1}" ${*:1:2} ${@: -1} ${#@} ${#*} ${#1}
printf '<%s>' "$@"; echo; printf '<%s>' "$*"; echo; printf '<%s>' $@; echo; printf '<%s>' "x$@y"; echo
IFS=,; echo "$*" $*; printf '<%s>' "$*" "${*:1:2}"; echo; unset IFS
printf '<%s>' "${@/o/0}"; echo; printf '<%s>' "${@#t}" "${@^}"; echo
set --; printf '<%s>' "$@" end; echo; printf '<%s>' "$*" end; echo; printf '<%s>' "a$@"; echo; echo "${@:-none}" ${1:-no}
x=abab; echo "${x/a/'b c'}" "${x/a/\"}" ${x//b/"q r"} "${x//a/&&}" "${x//a/\&}" "${x//a/'&'}"
amp='<&>'; echo "${x//a/$amp}" "${x//a/"$amp"}"
p='*'; y='a*b*c'; echo "${y//"$p"/-}" "${y//$p/-}" "${y//\*/-}" "${y#a\*}" "${y%"*c"}"
sl=a/b/c; echo ${sl//\//.} ${sl////-} "${sl//'/'/_}"
echo "${x:$((1)):2}" "${x:1<2?1:0}" ${x:x[0]:1}
q='a "quoted" $word'; echo "${q@Q}" "${q@A}"; n=$'new\nline'; echo "${n@Q}"; esc='a\tb'; echo "${esc@E}"
echo "${x}y" "$x[0]" "$x-1" "$x:y" "${x}[1]" $x.txt
bs='a\b'; echo $bs "$bs" "${bs//\\/x}" "${bs/\\/\\\\}"
long=aaaaaaaaaa; echo ${long//a/bb} ${long/#a*a/z} ${long%%a} "${long//}" ${long/a}
empty=; echo "[${empty/a/b}]" "[${empty/#/pre}]" "[${long/%/post}]"
