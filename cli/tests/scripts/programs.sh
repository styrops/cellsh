#!/bin/bash
# Longer programs, in the way people write them.
declare -A seen; primes=()
is_prime() { local n=$1 i; ((n < 2)) && return 1; for ((i = 2; i * i <= n; i++)); do ((n % i == 0)) && return 1; done; return 0; }
for ((n = 0; n < 60; n++)); do if is_prime "$n"; then primes+=("$n"); fi; done; echo "${primes[*]}"
sort_numbers() { local -a a=("$@"); local i j t; for ((i = 0; i < ${#a[@]}; i++)); do for ((j = 0; j < ${#a[@]} - i - 1; j++)); do if ((a[j] > a[j + 1])); then t=${a[j]}; a[j]=${a[j + 1]}; a[j + 1]=$t; fi; done; done; echo "${a[@]}"; }
sort_numbers 5 3 99 1 42 -7 0
text='the quick brown fox jumps over the lazy dog the end'; for word in $text; do ((seen[$word]++)); done; echo "the: ${seen[the]} fox: ${seen[fox]} total: ${#seen[@]}"
reverse() { local s=$1 out= i; for ((i = ${#s} - 1; i >= 0; i--)); do out+=${s:i:1}; done; printf '%s\n' "$out"; }; reverse 'hello wörld'
hanoi() { local n=$1; ((n == 0)) && return; hanoi $((n - 1)) "$2" "$4" "$3"; ((++moves)); hanoi $((n - 1)) "$4" "$3" "$2"; }; hanoi 6 A C B; echo "moves $moves"
csv='name,age
ada,36
alan,41'
{ IFS=, read -ra head; while IFS=, read -ra row; do for i in "${!head[@]}"; do printf '%s=%s ' "${head[i]}" "${row[i]}"; done; echo; done; } <<< "$csv"
fib() { local a=0 b=1 i; for ((i = 0; i < $1; i++)); do ((a = a + b, b = a - b)); done; echo $a; }; for i in 10 50 90; do fib $i; done
stack=(); push() { stack+=("$1"); }; pop() { REPLY=${stack[-1]}; unset 'stack[-1]'; }
rpn() { local t; for t; do case $t in [0-9]*) push "$t";; [-+*/]) pop; local b=$REPLY; pop; push $((REPLY $t b));; esac; done; pop; echo "$REPLY"; }; rpn 3 4 + 2 '*' 7 /
usage() { cat <<-END
	usage: ${0##*/x} [-v]
	  -v  more
	END
}; cat() { while IFS= read -r line; do echo "$line"; done; }; usage | { read a b; echo "$a"; }
json=$(printf '{"items":[%s]}' "$(IFS=,; echo "${primes[*]:0:4}")"); echo "$json"
config='host = example
port=80
# comment
  name =  x y  '
while IFS='=' read -r k v; do [[ $k =~ ^[[:space:]]*# || -z $k ]] && continue; k=${k//[[:space:]]/}; v=${v#"${v%%[![:space:]]*}"}; v=${v%"${v##*[![:space:]]}"}; echo "[$k]=[$v]"; done <<< "$config"
hex() { printf '%02x' "'$1"; }; s=cell; for ((i=0;i<${#s};i++)); do hex "${s:i:1}"; done; echo
gcd() { (( $2 == 0 )) && echo "$1" || gcd "$2" $(($1 % $2)); }; gcd 1071 462
join() { local IFS=$1; shift; echo "$*"; }; join , a b c; join '' x y
matrix=("1 2 3" "4 5 6"); for r in "${matrix[@]}"; do set -- $r; echo $(($1 + $2 + $3)); done
retry() { local n=0; until "$@"; do ((++n >= 3)) && return 1; done; echo "ok after $n"; }; count=0; flaky() { ((++count > 2)); }; retry flaky; retry false; echo $?
echo "${FUNCNAME[0]-none}"; trace() { echo "${FUNCNAME[*]}"; }; outer() { trace; }; outer
