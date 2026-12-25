# ls, cat, head, mkdir, rm and find, compared with the GNU programs.
exec 2>/dev/null

show() { echo "\$ $*"; "$@"; echo "= $?"; }
# GNU find has no fixed order.
sorted() {
    local lines i j line
    echo "\$ $*"
    mapfile -t lines < <("$@")
    for ((i = 1; i < ${#lines[@]}; i++)); do
        line=${lines[i]}
        for ((j = i; j > 0; j--)); do
            [[ ${lines[j-1]} > $line ]] || break
            lines[j]=${lines[j-1]}
        done
        lines[j]=$line
    done
    printf '%s\n' "${lines[@]}"
}

show mkdir a
show mkdir a
show mkdir no/such
show mkdir -p x/y/z x/y
show mkdir -v b "with space"
show mkdir
echo one > a/1.txt
printf 'one\ntwo\n\n\n\nthree' > a/2.txt
echo text > .hidden
> a/empty
for i in {1..30}; do echo "line $i"; done > long
echo inside > x/y/z/deep.md

show ls
show ls -a
show ls -A
show ls a b
show ls -1 a/1.txt a long
show ls -d a long
show ls -p
show ls -F x
show ls -R x
show ls -r a
show ls -S a
show ls no
show ls -- a

show cat a/1.txt a/2.txt
show cat -n a/2.txt long
show cat -b a/2.txt
show cat -s a/2.txt
show cat -ns a/2.txt
show cat no a/1.txt
show cat a
show cat - < a/1.txt
cat < a/1.txt
echo piped | cat - a/1.txt

show head long
show head -n 3 long
show head -3 long
show head -n3 long
show head -n -27 long
show head --lines=2 long a/2.txt
show head -q -n 1 long a/1.txt
show head -v -n 1 a/1.txt
show head -c 7 long
show head -c -200 long
show head -n 0 long
show head -n x long
show head no
echo from input | head -n 1

sorted find
sorted find .
sorted find a x
sorted find a/ -name '*.txt'
sorted find . -type f
sorted find . -type d
sorted find . -maxdepth 1
sorted find . -mindepth 2 -type f
sorted find . -name '*.txt' -o -name '*.md'
sorted find . '(' -name '*.txt' -o -name '*.md' ')' -print
sorted find . ! -name '*.txt' -type f
sorted find . -not -type d -iname 'LONG'
sorted find . -empty
sorted find . -type f -size -1k
sorted find . -size +20c -type f
sorted find . -size 4c
sorted find . -path './x/*'
sorted find . -name y -prune -o -type d -print
sorted find . -name '[0-9]*'
sorted find . -name '.*'
show find x -depth
show find x -type f -print -quit
show find no
show find . -bogus
show find . -name
show find . '(' -name a
sorted find a -newer long
while IFS= read -r -d '' file; do echo "<$file>"; done < <(find x -type f -print0)

show rm a/1.txt
show rm a/1.txt
show rm -f a/1.txt
show rm x
show rm -r x
show rm -d "with space"
show rm -rf no
show rm -f
show rm
show rm a/2.txt no long
show rm -rv b
show find a -type f -delete
show rm -d a
mkdir -p d/e; > d/f; > d/e/g
show find d -name e -prune -o -name f -delete
show find d -delete
show rm -r .
> -odd
show rm -- -odd
show ls -A
[ -e a ]; echo $?

# The folder a program runs in is the folder of the shell.
mkdir -p p/q; cd p/q; echo here > file
show ls
show cat ../q/file
show cat ./../q/./file
show ls ..
cd ..
show rm q/file
(cd q; echo sub > new; ls)
show cat q/new
