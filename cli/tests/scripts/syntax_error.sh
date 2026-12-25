echo before
eval 'if'; echo $?
eval 'echo )'; echo $?
echo fine; (( 1 + ))
echo still $?
for x in a b; do echo $x; done done
echo never
