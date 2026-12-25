case $# in 0) echo none ;; esac; case "a|b" in "a|b") echo pipe;; esac; case x in [a-z]|[0-9]) echo cls;; esac; case '[' in '[') echo br;; esac; case ']' in []]) echo rb;; esac; case a in ?) echo q;; esac; case ab in ?) ;; ??) echo qq;; esac
case abc in a*c) echo y;; esac; x=; case $x in '') echo e;; esac; case a/b in *) echo sl;; esac; case $'\n' in $'\n') echo nl;; esac; case -- in -*) echo dash;; esac; case 'a b' in *' '*) echo sp;; esac
f() { for i in 1 2; do return $i; done; }; f; echo $?; g() { while :; do (exit 3); return; done; }; g; echo $?; h() { local i; for i in 1 2 3; do if ((i==2)); then continue; fi; echo -n $i; done; echo; }; i=keep; h; echo $i
f() { echo "$1"; [ "$1" -gt 0 ] && f $(($1-1)); return 0; }; f 3; f() { echo a >&2; echo b; } 2>&1; f | { read x; read y; echo $x$y; }
! false && echo n1; ! true || echo n2; true && false || echo n3; false || false || echo n4; { true; } && { echo n5; }; (false) || echo n6; if ! (exit 2); then echo n7; fi; false; echo $?; ! false | true; echo $?
if true; then if false; then echo x; elif true; then echo nested; fi; fi; if [ -z "$nope" ]; then echo z; fi; while read a; do case $a in 2) break;; esac; echo r$a; done <<< $'1\n2\n3'; for a in 1 2 3; do case $a in 2) continue;; esac; echo c$a; done
i=0; until ((i>=3)); do echo -n $((i++)); done; echo; for ((;;)); do break; done; for ((i=0;i<3;i++)) { echo -n $i; }; echo; for i in 1 2; { echo -n $i; }; echo; for ((i=0;i<2;i++)) do echo -n $i; done; echo
select x in a b; do echo "$x $REPLY"; break; done <<< 2 2>/dev/null; select x in a b; do echo "[$x]"; done <<< 9 2>/dev/null
f() { echo f1; }; f2() { f() { echo f3; }; }; f; f2; f; unset -f f; type f >/dev/null 2>&1; echo $?; function a-b.c { echo odd; }; a-b.c; function x { echo x; } ; x; y () { echo y; } ; y
trap 'echo t1' EXIT; (exit 3); echo $?; (trap 'echo t2 $?' EXIT; exit 4); echo $?; f() { trap 'echo err $?' ERR; false; }; f; false; trap - ERR; x=$(trap 'echo t3' EXIT; echo body); echo "$x"
set -e; f() { false; echo reached; }; f && echo and; if f; then echo if; fi; ! f; x=$(f) || echo sub; { false; } || echo grp; for i in 1; do false || :; done; [[ a == b ]] || :; (( 0 )) || :; set +e; (set -e; for i in 1 2; do false; done; echo no); echo $?; (set -e; while :; do false; done); echo $?; (set -e; case a in a) false;; esac; echo no); echo $?
(set -e; f() { (exit 5); }; f; echo no); echo $?; (set -e; true | false; echo no); echo $?; (set -e; false | true; echo yes); (set -e; eval false; echo no); echo $?; (set -e; x=$(exit 7); echo no); echo $?; (set -e; local x 2>/dev/null; echo no); echo $?; (set -e; { echo a; false; } | :; echo yes)
echo 'x=5; exit 3' > s; (. ./s; echo no); echo $?; echo 'return 4' > s; . ./s; echo $?; echo 'echo $0 $# $1' > s; . ./s q | { read a b; echo $b; }; echo 'f() { echo lib; }' > s; . ./s; f; . ./nothere 2>/dev/null; echo $?; eval; echo $?; eval 'for i in 1 2; do
echo ev$i
done'; eval "f() { echo 'q s'; }"; f; eval 'exit 9' | :; echo $?; x='a b'; eval "y='$x'"; echo "$y"; eval 'echo "$x"' ; eval echo '"$x"'
(exit 256); echo $?; (exit -1); echo $?; (exit 300); echo $?; f() { return 256; }; f; echo $?; nosuch 2>/dev/null; echo $?; /no/such 2>/dev/null; echo $?; / 2>/dev/null; echo $?; > notx; ./notx 2>/dev/null; echo done; '' 2>/dev/null; echo $?
echo a & wait; echo b & wait; echo c; { echo d; } & wait $!; echo $?; (sleep_=1; exit 5) & p=$!; wait $p; echo $?; wait; echo $?; echo e | while read x; do echo "w$x"; done; x=0; echo 1 | x=1; echo $x; echo 1 | { x=1; }; echo $x; true | { exit 3; }; echo $?
time_=1; echo $time_; time true 2>/dev/null; echo $?; set -- 1 2 3; while (($#)); do echo -n $1; shift; done; echo; set -- a; f() { set -- x y; echo $#; }; f; echo $#; f() { shift; echo "$@"; }; f 1 2 3; readonly rr=1; (rr=2; echo no) 2>/dev/null; echo $?; f() { local rr=2; echo no; } 2>/dev/null; f; echo $?
exec 2>/dev/null; if then echo x; fi
echo never
