r() { (eval "$1"); echo "= $?"; }
r 'set -e; false; echo no'; r 'set -e; false || true; echo yes'; r 'set -e; if false; then :; fi; echo yes'; r 'set -e; ! true; echo yes'; r 'set -e; false && true; echo yes'; r 'set -e; true && false; echo no'
r 'set -e; f() { false; echo in; }; f; echo no'; r 'set -e; f() { false; echo in; }; f || true; echo yes'; r 'set -e; f() { false; echo in; }; if f; then echo t; fi'; r 'set -e; x=$(false); echo no'; r 'set -e; echo $(false); echo yes'; r 'set -e; f() { local x=$(false); echo yes; }; f'
r 'set -e; (false); echo no'; r 'set -e; { false; echo in; }; echo no'; r 'set -e; false | true; echo yes'; r 'set -eo pipefail; false | true; echo no'; r 'set -e; while false; do :; done; echo yes'; r 'set -e; f() { false && true; }; f; echo no'; r 'set -e; { false && true; }; echo yes'
r 'set -e; ((0)); echo no'; r 'set -e; [[ a == b ]]; echo no'; r 'set -e; x=$(false; echo sub); echo $x'; r 'set -e; shopt -s inherit_errexit; x=$(false; echo sub); echo no'; r 'set -e; trap "echo trapped" ERR; false'; r 'set -e; trap "echo exiting \$?" EXIT; false'
r 'set -u; echo ${x-ok}; echo $x; echo no' 2>/dev/null; r 'set -u; a=(); echo "${a[@]}" ok'; r 'set -u; echo $1' 2>/dev/null; r 'set -u; echo "$@" ok'; r 'set -u; ((x=nope+1)); echo no' 2>/dev/null; r 'echo ${x:?message}; echo no' 2>/dev/null
set -o pipefail; false | true; echo $?; true | false | true; echo $? ${PIPESTATUS[@]}; set +o pipefail; false | true; echo $? "${PIPESTATUS[*]}"; (exit 3) | (exit 4); echo ${PIPESTATUS[0]} $?
set -e; echo $-; set +e; for i in 1 2; do false; done; echo $?
echo a | read x; echo "[$x]"; shopt -s lastpipe; echo a | read x; echo "[$x]"
readonly k=1; k=2; echo never
echo after $?
set -x; true 2>/dev/null; set +x
f() { return 2; }; f || echo "code $?"; f; echo $?; x=$(exit 6); echo $?; x=$(exit 6) true; echo $?
set -e
echo last
false
echo never
