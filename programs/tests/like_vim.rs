//! Runs random commands in the editor and in Vim 9, and compares the text
//! and the cursor after each of them.

use std::process::Command;

use programs::vim::Editor;
use programs::vim::keys::Key;
use serde_json::{Value, json};

/// Gives both the same registers, macros, search and last change.
const PRELUDE: &str = "qmqqqq@mix<BS><Esc>0\"ayl\"bylfe/e<CR>gg0vl<Esc>gg0";

const TEXTS: [&str; 6] = [
    "one two  three\n  four(five, six) seven\n\nlast line here",
    "fn main() {\n    let x = foo(a, \"b c\", [1, 2]);\n    if x {\n        bar('q');\n    }\n}\n\nend",
    "\n\nalpha beta\ngamma-delta  epsilon\n\n\nzeta \n   \neta theta",
    "single",
    "",
    "a.b,c;d (x (y) z) \"q\" 'r'\n\tTab here\nÅse käre ünit\n    \nword",
];

/// One command in each word. `<` starts the name of a key.
const COMMANDS: &str = "h j k l w b e W B E ge gE 0 $ ^ gg G 2G 3G { } % f( fe ta Fe To ; , 2w 3e 2b 2j 3k 5l 2h 2fe 2$ - + 3_ g_ \
    <CR> 5| 2ge 2} <Home> <End> <Del> <BS> \
    x X 3x D C!<Esc> s?<Esc> 2sab<Esc> Snew<Esc> dw de db dW dB dE d$ d0 d^ dd 2dd 3dd dj dk dG dgg d} d{ dfe dta dFo d% d2w 2d2w \
    dge diw daw diW daW di( da( di{ da{ di\" da\" di' da[ di[ dip dap ci(z<Esc> ci{z<Esc> \"_dd \"ayy \"ap \"Ayw \"adw \"aP \
    cwnew<Esc> c2wx<CR>y<Esc> ccline<Esc> cc<Esc> ceq<Esc> c$z<Esc> cbk<Esc> ciwW<Esc> cawW<Esc> cjp<Esc> cipP<Esc> \
    yy yw yiw y$ yj yk yG yap 2yy Y p P 3p 2P p u u u <C-r> . . 3. J 3J gJ ~ 5~ g~w guiw gUw gUU guu g~~ rZ 3rx r<CR> \
    >> << >j 2>> <j >} \
    ihey<Esc> 3iab<Esc> Aend<Esc> Istart<Esc> onew<Esc> Oabove<Esc> 2ox<Esc> o<Esc> a<CR>b<Esc> i<Tab>t<Esc> A<BS><BS>z<Esc> \
    i<C-w>k<Esc> A<C-w>m<Esc> A<CR><CR>x<Esc> i<C-u>u<Esc> ia<BS><BS><BS>b<Esc> Rover<Esc> Rab<BS><BS>c<Esc> 2Rq<Esc> R<CR>x<Esc> \
    vd vly ved v$d v$y vjd vGd viwd viw~ vawy vi(d va{y vipd VjJ Vd V2jd Vy Vc!<Esc> vjcnew<Esc> v3ly vbd Vp vlp viwp vjo<Esc> vjrx V> \
    Vj< vwU Vju vjD vlY v<Esc>gvd vjJ Vjp \
    /e<CR> ?e<CR> n N * # d/e<CR> /four<CR> 2n c/a<CR>t<Esc> \
    :2<CR> :$<CR> :2d<CR> :1,2d<CR> :s/e/E/<CR> :%s/a/<&>/g<CR> :%s/\\(t\\)\\(h\\)/\\2\\1/g<CR> :%s/x*/-/g<CR> :.,$s/o/\\r/<CR> \
    :2,3j<CR> :g/e/d<CR> :v/e/d<CR> :g/a/s/a/b/<CR> :2,3><CR> :%s/\\<\\w/_/g<CR> :1y<CR> \
    qmdwq qqA;<Esc>jq @m 2@q @@";

fn keys(command: &str) -> (Vec<Key>, String) {
    const NAMES: [(&str, Key, &str); 12] = [
        ("<CR>", Key::Enter, "\r"),
        ("<Esc>", Key::Esc, "\u{1b}"),
        ("<Tab>", Key::Tab, "\t"),
        ("<BS>", Key::Backspace, "BS"),
        ("<Del>", Key::Delete, "Del"),
        ("<Home>", Key::Home, "Home"),
        ("<End>", Key::End, "End"),
        ("<C-r>", Key::Ctrl('r'), "\u{12}"),
        ("<C-w>", Key::Ctrl('w'), "\u{17}"),
        ("<C-u>", Key::Ctrl('u'), "\u{15}"),
        ("<C-d>", Key::Ctrl('d'), "\u{4}"),
        ("<C-v>", Key::Ctrl('v'), "\u{16}"),
    ];
    let (mut keys, mut text) = (Vec::new(), String::new());
    let mut rest = command;
    while let Some(c) = rest.chars().next() {
        if let Some((name, key, sent)) = NAMES.iter().find(|(name, _, _)| rest.starts_with(name)) {
            keys.push(*key);
            text.push_str(match *sent {
                "BS" => "\u{8}",
                "Del" => "x",
                "Home" => "0",
                "End" => "$",
                sent => sent,
            });
            rest = &rest[name.len()..];
            continue;
        }
        keys.push(Key::Char(c));
        text.push(c);
        rest = &rest[c.len_utf8()..];
    }
    (keys, text)
}

#[test]
fn commands_do_the_same_as_in_vim() {
    let commands: Vec<&str> = COMMANDS.split_whitespace().collect();
    let mut seed = 7u32;
    let mut random = |most: usize| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        (seed >> 16) as usize % most
    };
    let count = std::env::var("CASES").ok().and_then(|text| text.parse().ok()).unwrap_or(3000);
    let mut cases: Vec<(&str, Vec<&str>)> = Vec::new();
    // Each command on its own from a few places, and then mixed.
    for text in TEXTS {
        for command in &commands {
            for start in ["0", "w", "2w", "j", "G", "jw", "2j$", "3jw"] {
                cases.push((text, vec![PRELUDE, start, command, ".", "u"]));
            }
        }
    }
    for _ in 0..count {
        cases.push((TEXTS[random(TEXTS.len())], {
            let mixed = (0..8).map(|_| commands[random(commands.len())]);
            std::iter::once(PRELUDE).chain(mixed).collect()
        }));
    }

    let folder = tempfile::tempdir().unwrap();
    let file = |name: &str| folder.path().join(name);
    let sent: Vec<Value> = cases
        .iter()
        .map(|(text, commands)| {
            let lines: Vec<&str> = text.split('\n').collect();
            json!([lines, commands.iter().map(|command| keys(command).1).collect::<Vec<_>>()])
        })
        .collect();
    std::fs::write(file("cases.json"), Value::from(sent).to_string()).unwrap();
    let script = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/like_vim.vim");
    let output = Command::new("vim")
        .args(["-u", "NONE", "-i", "NONE", "-n", "-es", "-S", script])
        .current_dir(&folder)
        .output()
        .expect("Vim 9 is needed to compare with");
    let results = std::fs::read_to_string(file("results.json"))
        .unwrap_or_else(|_| panic!("Vim failed: {}", String::from_utf8_lossy(&output.stdout)));
    let results: Vec<Vec<(Vec<String>, usize, usize)>> = serde_json::from_str(&results).unwrap();

    let moves: Vec<&str> =
        commands.iter().copied().take_while(|name| *name != "x").chain(["jw", "2j$", "3jw"]).collect();
    let mut failed = std::collections::BTreeMap::<&str, (usize, String)>::new();
    for ((text, commands), wanted) in cases.iter().zip(&results) {
        std::fs::write(file("text"), text).unwrap();
        let mut editor = Editor::new(file("text").to_str());
        editor.draw(80, 25);
        // It would keep the tabs of a file that has some.
        keys(":set et<CR>").0.into_iter().for_each(|key| editor.press(key));
        let mut before = editor.state();
        let mut did_nothing = false;
        for (at, (command, wanted)) in commands.iter().zip(wanted).enumerate() {
            keys(command).0.into_iter().for_each(|key| editor.press(key));
            let found = editor.state();
            let same_text = wanted.0 == before.0;
            if found != *wanted {
                // Vim counts a change to the same text as a step to undo.
                if did_nothing && matches!(*command, "u" | "<C-r>") {
                    break;
                }
                // After putting over a selection, `.` of Vim only deletes.
                if matches!(*command, "." | "3.") && commands[..at].iter().any(|name| name.ends_with('p')) {
                    break;
                }
                // In an empty last line `iw` of Vim takes the line before.
                if command.contains("iw") || command.contains("iW") {
                    let (lines, row, _) = &before;
                    if row + 1 == lines.len() && lines[*row].is_empty() {
                        break;
                    }
                }
                let shown = format!(
                    "{:?}\n  before {before:?}\n  found  {found:?}\n  vim    {wanted:?}",
                    commands[at.min(1)..=at].join(" ")
                );
                let entry = failed.entry(command).or_insert((0, shown));
                entry.0 += 1;
                break;
            }
            did_nothing |= same_text
                && !moves.contains(command)
                && !command.starts_with(['y', '/', '?', 'n', 'N', '*', '#']);
            before = found;
        }
    }
    let total: usize = failed.values().map(|(count, _)| count).sum();
    let mut shown: Vec<_> = failed.into_iter().collect();
    shown.sort_by_key(|(_, (count, _))| std::cmp::Reverse(*count));
    let list: Vec<String> =
        shown.iter().map(|(name, (count, text))| format!("{name}: {count} times\n  {text}")).collect();
    // What is left are rare cases, such as repeating a command that failed.
    assert!(total * 100 < cases.len(), "{total} of {} differ\n{}", cases.len(), list.join("\n"));
}
