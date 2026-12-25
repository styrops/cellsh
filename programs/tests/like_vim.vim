" Reads cases from cases.json, runs them and writes the results.
set nocompatible backspace=indent,eol,start autoindent expandtab shiftwidth=4 softtabstop=4 noswapfile
set nomodeline nowrapscan wrapscan nojoinspaces startofline viminfo= belloff=all report=9999 lines=24 columns=80
let results = []
for [text, commands] in json_decode(join(readfile('cases.json'), "\n"))
    enew!
    setlocal nofixeol
    let @" = ''
    let undo = &undolevels
    set undolevels=-1
    call setline(1, text)
    let &undolevels = undo
    call cursor(1, 1)
    let states = []
    for command in commands
        silent! call feedkeys(command, 'tx')
        call add(states, [getline(1, '$'), line('.') - 1, charcol('.') - 1])
    endfor
    call add(results, states)
endfor
call writefile([json_encode(results)], 'results.json')
qall!
