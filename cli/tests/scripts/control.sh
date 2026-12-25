if true; then echo a; fi; if false; then echo b; else echo c; fi; if false; then :; elif true; then echo d; else echo e; fi
if false; then echo x; fi; echo $?
for x in 1 2 3; do [ $x = 2 ] && continue; echo $x; done; for x in; do echo never; done; echo "[$x]"
for i in 1 2 3; do for j in a b c; do [ $j = b ] && continue 2; [ $i = 3 ] && break 2; echo $i$j; done; done
n=0; while [ $n -lt 3 ]; do n=$((n+1)); echo w$n; done; until [ $n -eq 0 ]; do ((n--)); done; echo $n
while :; do break; done; echo $?; while false; do :; done; echo $?
case hello in h*) echo glob;; hello) echo never;; esac; case x in a|x|b) echo alt;; esac; case "" in "") echo empty;; esac
case abc in a*) echo one;;& *c) echo two;& zzz) echo three;; *) echo four;; esac; case q in a) ;; esac; echo $?
case "a b" in a\ b) echo esc;; esac; v='*'; case foo in "$v") echo quoted;; $v) echo unquoted;; esac
case 5 in [0-9]) echo digit;; esac; case B in [[:upper:]]) echo upper;; esac; case - in [!a-z]) echo not;; esac
case x in (x) echo paren;; esac
case if in if) echo keyword;; esac
f() { echo "f $# $1"; return 3; }; f a b; echo $?; function g { echo g; }; g; function h() { echo h; }; h
f2() { local v=in; echo $v; v2=out; }; v=outer; f2; echo $v $v2; f3() { f3b; echo $dyn; }; f3b() { dyn=set; }; f3() { local dyn=l; f3b; echo $dyn; }; f3; echo "[$dyn]"
fact() { [ $1 -le 1 ] && echo 1 || echo $(( $1 * $(fact $(($1-1))) )); }; fact 10
{ echo group; false; }; echo $?; (echo sub; exit 4); echo $?; (x=changed; echo $x); echo $x
true && echo and; false || echo or; false && echo no; echo $?; true || echo no && echo yes; ! true; echo $?; ! false; echo $?
if ! false; then echo neg; fi; if [ 1 = 1 ] && [ 2 = 2 ]; then echo both; fi
for x in a b; do echo $x; done > out; while read l; do echo "read $l"; done < out
i=0; while true; do i=$((i+1)); if [ $i -gt 5 ]; then break; elif [ $((i%2)) = 0 ]; then continue; fi; echo i$i; done
for f in {a..c}{1..2}; do echo -n "$f "; done; echo; set -- p q; for z; do echo -n "$z "; done; echo; for z do echo -n $z; done; echo
echo one; echo two & wait; echo $?; (exit 7) & wait $!; echo $?
eval 'echo ev$((1+1))'; eval "a=5; echo \$a"; cmd='echo from var'; $cmd; c2='echo "q"'; $c2; eval "$c2"
if (( 5 > 3 )) && [[ a < b ]]; then echo mix; fi
outer() { inner() { echo inner; }; inner; }; outer; inner; unset -f inner; inner 2>/dev/null; echo $?
recursive() { local n=$1; ((n==0)) && return 0; recursive $((n-1)); echo -n $n; }; recursive 5; echo
while read -r a b; do echo "$b-$a"; done <<END
1 2
3 4 5
END
if true
then
  echo multi
fi
for x in 1 \
  2; do
  echo $x
done
f() (
  cdx=1
  echo subfn
); f; echo "[$cdx]"
f() if true; then echo iffn; fi; f
f() { return; }; false; f; echo $?; f() { false; }; f; echo $?
break; echo $?
