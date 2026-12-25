a=(one "two three" four); echo ${a[0]} "${a[1]}" ${#a[@]} ${#a[1]} $a ${a[-1]}
printf '<%s>' "${a[@]}"; echo; printf '<%s>' "${a[*]}"; echo; printf '<%s>' ${a[@]}; echo
a+=(five); a[10]=ten; echo ${!a[@]} ${#a[@]}; a+=(eleven); echo ${!a[@]}; unset 'a[1]'; echo ${!a[@]} "${a[@]}"
echo "${a[@]:1:2}" "|" "${a[@]:10}" "|" "${a[@]: -1}"; echo "${a[@]/e/E}" "${a[@]%e}" "${a[@]^}"
b=([3]=c [1]=a z); echo ${!b[@]} ${b[@]}; c=("${a[@]}" new); echo ${#c[@]}; d=(); echo ${#d[@]} "${d[@]}" "[${d[*]}]"
s=scalar; s[2]=two; echo ${s[@]} ${!s[@]}; s+=x; echo ${s[0]}
declare -A m=([x]=1 [y z]=2); m[w]=3; echo ${m[x]} "${m[y z]}" ${m[w]} ${#m[@]} "${m[none]-unset}"
for k in "${!m[@]}"; do echo "$k=${m[$k]}"; done | { while read -r l; do n=$((n+1)); done; echo $n; }
m[x]+=0; echo ${m[x]}; unset 'm[x]'; echo ${#m[@]} ${m[x]-gone}; key='a b'; m[$key]=v; echo "${m[a b]}" "${m["a b"]}" "${m[$key]}"
declare -A one=([k]=v); echo "${one[@]}" "${!one[@]}"; [[ -v one[k] ]] && echo yes; [[ -v one[z] ]] || echo no
i=1; echo ${a[i+1]} ${a[$i+1]}; a[i+1]=changed; echo ${a[2]}
IFS=:; echo "${a[*]}"; p=(${PATHLIKE:-x:y:z}); echo ${#p[@]}; unset IFS
x=(1 2 3); x=("${x[@]:1}"); echo ${x[@]}; x=(0 "${x[@]}"); echo ${x[@]}; unset x; echo "[${x[@]}]" ${#x[@]}
f() { local l=(p q); l+=(r); echo ${l[@]}; }; f; echo "[${l[@]}]"
words='alpha beta  gamma'; w=($words); echo ${#w[@]} ${w[2]}; w=("$words"); echo ${#w[@]}
mapfile -t lines <<< $'l1\nl2 x\nl3'; echo ${#lines[@]} "${lines[1]}"; readarray lines2 <<< $'a\nb'; printf '%q ' "${lines2[@]}"; echo
mapfile -t -s 1 -n 1 part <<< $'l1\nl2\nl3'; echo "${part[@]}"; mapfile -d , -t c1 <<< a,b; declare -p c1
declare -a e; e[2]=x; declare -p e a; declare -A em; em=([q]=1); declare -p em; r=(1 2); declare -r r; declare -p r
n=(5 3 9); max=0; for v in "${n[@]}"; do ((v>max)) && max=$v; done; echo $max
copy=("${n[@]}"); copy[0]=x; echo ${n[0]} ${copy[0]}; y=(a b c); for i in ${!y[@]}; do echo -n "$i:${y[i]} "; done; echo
declare -A kv=(a 1 b 2); echo ${kv[a]} ${kv[b]}
