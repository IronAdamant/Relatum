fn expect(prog: &str, args: &[&str], file: &str) {
    let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
    let (code, out, err) = relatum::cli::run(&owned, prog, "", true);
    assert_eq!(code, 0, "{err}");
    assert_eq!(err, "");
    let expected = match file {
        "examen_h" => include_str!("fixtures/help/examen_h.txt"),
        "examen_init_h" => include_str!("fixtures/help/examen_init_h.txt"),
        "examen_new_h" => include_str!("fixtures/help/examen_new_h.txt"),
        "examen_ls_h" => include_str!("fixtures/help/examen_ls_h.txt"),
        "examen_get_h" => include_str!("fixtures/help/examen_get_h.txt"),
        "examen_supersede_h" => include_str!("fixtures/help/examen_supersede_h.txt"),
        "examen_check_h" => include_str!("fixtures/help/examen_check_h.txt"),
        "relatum_h" => include_str!("fixtures/help/relatum_h.txt"),
        "relatum_init_h" => include_str!("fixtures/help/relatum_init_h.txt"),
        "relatum_new_h" => include_str!("fixtures/help/relatum_new_h.txt"),
        "relatum_ls_h" => include_str!("fixtures/help/relatum_ls_h.txt"),
        "relatum_get_h" => include_str!("fixtures/help/relatum_get_h.txt"),
        "relatum_supersede_h" => include_str!("fixtures/help/relatum_supersede_h.txt"),
        "relatum_check_h" => include_str!("fixtures/help/relatum_check_h.txt"),
        "swarmnotes_h" => include_str!("fixtures/help/swarmnotes_h.txt"),
        "swarmnotes_init_h" => include_str!("fixtures/help/swarmnotes_init_h.txt"),
        "swarmnotes_new_h" => include_str!("fixtures/help/swarmnotes_new_h.txt"),
        "swarmnotes_ls_h" => include_str!("fixtures/help/swarmnotes_ls_h.txt"),
        "swarmnotes_get_h" => include_str!("fixtures/help/swarmnotes_get_h.txt"),
        "swarmnotes_supersede_h" => include_str!("fixtures/help/swarmnotes_supersede_h.txt"),
        "swarmnotes_check_h" => include_str!("fixtures/help/swarmnotes_check_h.txt"),
        other => panic!("unknown fixture {other}"),
    };
    // Relatum 1.5.0 adds options to get (--last) and check (--summary,
    // --json) the same way, and closing lines naming the commands added after
    // the original six to the top-level help.
    for (suffix, options) in [
        (
            "_get_h",
            include_str!("fixtures/help/relatum_get_options.txt"),
        ),
        (
            "_check_h",
            include_str!("fixtures/help/relatum_check_options.txt"),
        ),
    ] {
        if file.ends_with(suffix) {
            let (head, _) = expected.split_once("options:\n").unwrap();
            let (out_head, out_options) = out.split_once("options:\n").unwrap();
            assert_eq!(out_head, head, "{file}");
            assert_eq!(format!("options:\n{out_options}"), options, "{file}");
            return;
        }
    }
    if ["examen_h", "relatum_h", "swarmnotes_h"].contains(&file) {
        assert_eq!(out, format!("{expected}{MORE_COMMANDS}"), "{file}");
        return;
    }
    if file.ends_with("_ls_h") || file.ends_with("_new_h") {
        // Relatum's ls adds --limit, --since, --details, and --bodies, and
        // its new adds --supersedes and --batch, after the recorded
        // options. The usage line and everything before "options:" stay
        // byte for byte the recorded text; the options block is recorded
        // separately for the extended parser.
        let (head, _) = expected
            .split_once(
                "options:
",
            )
            .unwrap();
        let (out_head, out_options) = out
            .split_once(
                "options:
",
            )
            .unwrap();
        assert_eq!(out_head, head, "{file}");
        let options = if file.ends_with("_ls_h") {
            include_str!("fixtures/help/relatum_ls_options.txt")
        } else {
            include_str!("fixtures/help/relatum_new_options.txt")
        };
        assert_eq!(
            format!(
                "options:
{out_options}"
            ),
            options,
            "{file}"
        );
        return;
    }
    assert_eq!(out, expected, "{file}");
}

/// The closing lines of the top-level help (Relatum 1.8.0).
const MORE_COMMANDS: &str = "\nalso: edit (edit a live note in place; --sig/--signers for immutable notes),\n      search (search notes by text across ids, summaries, tags, and bodies),\n      append (add a dated section to a log note),\n      ready (one line: can the store be used; --json for tools)\n";

#[test]
fn help_matches_the_recorded_text() {
    for prog in ["examen", "relatum", "swarmnotes"] {
        expect(prog, &["-h"], &format!("{prog}_h"));
        expect(prog, &["--help"], &format!("{prog}_h"));
        for cmd in ["init", "new", "ls", "get", "supersede", "check"] {
            expect(prog, &[cmd, "-h"], &format!("{prog}_{cmd}_h"));
        }
    }
}

#[test]
fn argument_errors_match_the_recorded_text() {
    let cases = [
        (
            &[][..],
            2,
            "usage: relatum [-h] {init,new,ls,get,supersede,check} ...\nrelatum: error: the following arguments are required: cmd\n",
        ),
        (
            &["nope"][..],
            2,
            "usage: relatum [-h] {init,new,ls,get,supersede,check} ...\nrelatum: error: argument cmd: invalid choice: 'nope' (choose from 'init', 'new', 'ls', 'get', 'supersede', 'check')\n",
        ),
        (
            &["new"][..],
            2,
            "usage: relatum new [-h] --kind KIND --summary SUMMARY [--author AUTHOR]\n                   [--tags TAGS] [--body BODY]\n                   id\nrelatum new: error: the following arguments are required: id, --kind, --summary\n",
        ),
        (
            &["ls", "--kind"][..],
            2,
            "usage: relatum ls [-h] [--kind KIND] [--tag TAG] [--all] [scope]\nrelatum ls: error: argument --kind: expected one argument\n",
        ),
        (
            &["--bogus"][..],
            2,
            "usage: relatum [-h] {init,new,ls,get,supersede,check} ...\nrelatum: error: the following arguments are required: cmd\n",
        ),
        (
            &["ls", "--bogus"][..],
            2,
            "usage: relatum [-h] {init,new,ls,get,supersede,check} ...\nrelatum: error: unrecognized arguments: --bogus\n",
        ),
        (
            &["ls", "--all=true"][..],
            2,
            "usage: relatum ls [-h] [--kind KIND] [--tag TAG] [--all] [scope]\nrelatum ls: error: argument --all: ignored explicit argument 'true'\n",
        ),
        (
            &["get"][..],
            2,
            "usage: relatum get [-h] ids [ids ...]\nrelatum get: error: the following arguments are required: ids\n",
        ),
        (
            &["supersede", "only"][..],
            2,
            "usage: relatum supersede [-h] old new\nrelatum supersede: error: the following arguments are required: new\n",
        ),
        (
            &["check", "extra"][..],
            2,
            "usage: relatum [-h] {init,new,ls,get,supersede,check} ...\nrelatum: error: unrecognized arguments: extra\n",
        ),
    ];
    for (args, code, err) in cases {
        let owned: Vec<String> = args.iter().map(|arg| (*arg).to_string()).collect();
        let (got_code, out, got_err) = relatum::cli::run(&owned, "relatum", "", true);
        assert_eq!(out, "");
        assert_eq!(got_code, code, "{args:?}\n{got_err}");
        assert_eq!(got_err, err, "{args:?}");
    }
}
