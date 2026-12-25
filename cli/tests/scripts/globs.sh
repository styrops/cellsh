> a.txt; > b.txt; > c.log; > .hidden; > 'sp ace.txt'; > ab; > a1; > a2; > A3
echo *.txt; echo ?.txt; echo [ab].txt; echo [!a]*; echo *; echo .h*; echo a*; echo a[0-9]; echo a[[:digit:]]; echo *.none; echo "*.txt" \*.txt '*'.txt
for f in *.txt; do echo "<$f>"; done; x='*.txt'; echo $x; echo "$x"; a=(*.txt); echo ${#a[@]}; y=*.log; echo "$y" $y
shopt -s nullglob; echo x *.none y; shopt -u nullglob; shopt -s dotglob; echo *; shopt -u dotglob
shopt -s extglob
echo !(*.txt); echo @(a|b).txt; echo a?(1|2|b); echo +([a-z]).txt; echo *.@(log|none)
set -f; echo *.txt; set +f; [[ a.txt == *.txt ]] && echo m; [ -e *.log ] && echo one
echo {a,b,c}.txt {1..5} {5..1} {a..e} {01..03} {1..10..3} x{,y}z {a,b{1,2},c} {single} {a,b}{1,2} a{b "{a,b}" {-2..2} {z..w..2} {a,b},{c,d} "a"{1,2} {,} {1..3}{a..b}
v=1; echo {$v,2} {$v..3} ${v}{a,b}
case file.tar.gz in *.tar.@(gz|xz)) echo archive;; esac; f=foo.bar.baz; echo ${f%.@(baz|qux)} ${f##+(f|o)}
[[ foo == f+(o) ]] && echo plus; [[ foo == !(bar) ]] && echo nope; [[ bar == !(bar) ]] || echo right
shopt -s nocasematch; [[ ABC == abc ]] && echo nocase; case X in x) echo nocase2;; esac; shopt -u nocasematch
shopt -s nocaseglob; echo a[0-9]; shopt -u nocaseglob
IFS=.; p=a.txt; echo $p; unset IFS; q='a b'; echo > "$q"; echo a\ *; r="*"; echo a$r"b"
shopt -s failglob; echo *.none 2>/dev/null; echo never
echo $?
