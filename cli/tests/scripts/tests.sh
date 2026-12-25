t() { "$@"; echo -n "$? "; }
t [ a = a ]; t [ a = b ]; t [ a != b ]; t [ -z "" ]; t [ -n "" ]; t [ "" ]; t [ x ]; t [ ]; t test; t [ 1 -lt 2 ]; t [ 2 -le 1 ]; t [ 3 -gt 2 ]; t [ 3 -ge 3 ]; t [ 1 -eq 1 ]; t [ 1 -ne 1 ]; echo
t [ ! a = b ]; t [ ! x ]; t [ a = a -a b = b ]; t [ a = b -o b = b ]; t [ \( a = b \) -o x ]; t [ ! \( a = b \) ]; t [ -n ]; t [ = ]; t [ ! ]; t [ -z -z ]; t [ "(" x ")" ]; t [ a \< b ]; t [ " 5 " -eq 5 ]; echo
t [ a -eq 1 ] 2>/dev/null; t [ 1 -eq ] 2>/dev/null; t [ a b ] 2>/dev/null; t [ a = b c ] 2>/dev/null; t [ x 2>/dev/null; echo
> f; echo x > g; t [ -e f ]; t [ -f f ]; t [ -d f ]; t [ -d . ]; t [ -s f ]; t [ -s g ]; t [ -e none ]; t [ f -ef f ]; t [ -r f ]; t [ -L f ]; echo
[[ a == a ]]; echo -n $?; [[ a == b ]]; echo -n $?; [[ -z "" && -n x ]]; echo -n $?; [[ a == b || c == c ]]; echo -n $?; [[ ! a == b ]]; echo -n $?; [[ ( a == b || a == a ) && x ]]; echo $?
x='a b'; [[ $x == "a b" ]]; echo -n $?; [[ $x == a* ]]; echo -n $?; [[ $x == "a*" ]]; echo -n $?; p='a*'; [[ $x == $p ]]; echo -n $?; [[ $x == "$p" ]]; echo -n $?; [[ $u ]]; echo -n $?; [[ -n $x ]]; echo $?
[[ 10 -gt 9 ]]; echo -n $?; [[ 10 > 9 ]]; echo -n $?; [[ 1+1 -eq 2 ]]; echo -n $?; n=5; [[ n -eq 5 ]]; echo -n $?; [[ b > a ]]; echo $?
[[ 2024-05-17 =~ ^([0-9]{4})-([0-9]+)-([0-9]+)$ ]] && echo ${BASH_REMATCH[@]} ${BASH_REMATCH[2]}; [[ abc =~ b ]] && echo ${BASH_REMATCH[0]}; [[ abc =~ x ]]; echo $? ${#BASH_REMATCH[@]}
re='^a.c$'; [[ abc =~ $re ]]; echo -n $?; [[ abc =~ "$re" ]]; echo -n $?; [[ 'a.c' =~ a\.c ]]; echo -n $?; [[ abc =~ a\.c ]]; echo -n $?; [[ "a b" =~ a\ b ]]; echo -n $?; [[ "a b" =~ [[:space:]] ]]; echo -n $?; [[ 'x]' =~ []] ]]; echo -n $?; [[ foo =~ ^(foo|bar)$ ]]; echo $?
[[ -v n ]]; echo -n $?; [[ -v nope ]]; echo -n $?; [[ -o errexit ]]; echo $?
[[ a = a
&& b = b ]]; echo $?
[[ a == [ab] ]]; echo -n $?; [[ '[ab]' == "[ab]" ]]; echo -n $?; [[ \* == \* ]]; echo -n $?; [[ a == \* ]]; echo $?
[[ -f f && ! -d f ]] && echo file; [[ -t 99 ]]; echo $?; [ -t 99 ]; echo $?
