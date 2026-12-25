# grep, compared with GNU grep.
exec 2>/dev/null
show() { echo "\$ $*"; "$@"; echo "= $?"; }

mkdir -p kb/docs kb/.git
printf '%s\n' 'Pump P-101 trips at 85 degrees.' 'pump p-102 is fine' '' 'a+b (c) {d} [e] a.b' 'foo_bar foo bar' \
    'the end 2026-10-27' 'aaa' 'ab abab' 'back\slash' > kb/a.md
printf 'one\ntwo\nthree\nfour\nfive\ntwo\nsix\nseven\neight\ntwo' > kb/docs/b.txt
printf 'two\0binary' > kb/bin
echo 'two hidden' > kb/.git/config
cd kb

for options in '' -i -v -c -n -o -w -x -l -L -h -H -q -in -on -vc -m1 -s; do
    show grep $options pump a.md
    show grep $options two docs/b.txt a.md
done
for pattern in 'P-1[0-9]*' '^pump' 'fine$' '^$' 'a+b' 'a\+b' '(c)' '\(ab\)\{2\}' 'a\{3\}' 'a{3}' '{d}' '[[:digit:]]\{4\}' \
    'foo\|end' '\bfoo\b' '\<bar' 'foo\>' '\w\+_\w*' '*' 'a*b' '^*' 'x$y' '[]e]' '[^a-z ]' '\.' 'a.b' '[\]' 'back\\' 'a\?b' '[' '\(' \
    'a^b' '\s[0-9]' '\(^aaa\)' '\(aaa$\)' ; do
    show grep "$pattern" a.md
    show grep -o "$pattern" a.md
done
for pattern in 'a+b' 'a\+b' '(c)' '\(c\)' '(ab){2}' 'a{3}' 'a{2,}' 'a{,2}b' '{d}' '\{d\}' 'foo|end' '(foo|bar) ?' '^(Pump|pump)' \
    '[0-9]{4}-[0-9]{2}' '^$' 'fine$|end' '\bp' '[+(]' 'x|' '(' 'a{1' 'colou?r' '^.{3}$'; do
    show grep -E "$pattern" a.md
done
show grep -F 'a+b (c)' a.md
show grep -F 'a.b' a.md
show grep -Fx 'aaa' a.md
show grep -P '\d{4}-\d\d' a.md
show grep -Pio 'pump\s+\S+' a.md
show grep -e aaa -e fine a.md
show grep $'aaa\nfine' a.md
printf 'aaa\nfine\n' > patterns
show grep -f patterns a.md
> patterns
show grep -f patterns a.md
show grep '' docs/b.txt

for options in -A1 -B1 -C1 -1 '-A 2 -n' '-B2 -m1' '-A1 -m1' '-C1 -v' '-nC0' '-C1 -H' '-c -C1' '-o -A1'; do
    show grep $options two docs/b.txt
    show grep $options 'two' docs/b.txt a.md
done
show grep -r 'aaa'
show grep -r 'aaa' .
show grep -rn 'three' docs
show grep -rl 'fine' ./
show grep -r 'eight' --include='*.txt'
show grep -r 'eight' --include='*.md'
show grep -r 'fine' --exclude='*.md' .
show grep -rc 'one' docs
show grep -rh 'three' docs
show grep -r hidden --exclude-dir=.git .
show grep -rIl two docs
show grep two bin
show grep -a -c two bin
show grep -c two bin
show grep -I two bin
show grep two no a.md
show grep two docs
show grep -q aaa no a.md
show grep -s two no
show grep --color=always zzz a.md
show grep --bogus x a.md
show grep
show grep -e
printf 'x\ntwo\n' | grep -n two
printf 'x\ntwo\n' | grep two - a.md
show grep -H two < docs/b.txt
show grep -- -10 a.md
if grep -q aaa a.md; then echo yes; fi

# Colours, sign by sign.
for options in '' -n -H -Hn -o -on -v -c -l -i -C1 -nC1 -vC1 -oH -w -x; do
    show grep --color=always $options two docs/b.txt
    show grep --color=always $options -e two -e o docs/b.txt a.md
done
show grep --color=always 'x*' a.md
show grep --color=never two docs/b.txt
show grep --color=auto two docs/b.txt
show grep --color two docs/b.txt
