use super::*;

fn write_rule(
    folder: &Path,
    file: &RulesFile,
    lines: &str,
    replaces: Option<&str>,
) -> Result<PathBuf, RuleWriteError> {
    static NEXT_ITEM: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(1);
    let id = NEXT_ITEM.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    super::write_rule(
        folder,
        file,
        lines,
        replaces,
        id,
        chrono::DateTime::UNIX_EPOCH,
    )
    .map(|(path, _)| path)
}

fn folder() -> tempfile::TempDir {
    tempfile::tempdir().unwrap()
}

fn paths(list: &[&str]) -> BTreeSet<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// orchestrator-rules.allium: FolderComesFromTheEnvironment.
#[test]
fn the_folder_is_the_variable_else_the_default_under_home() {
    let home = Path::new("/home/op");
    assert_eq!(
        orchestrator_rules_folder(Some("/rules"), home),
        PathBuf::from("/rules")
    );
    assert_eq!(
        orchestrator_rules_folder(Some("notes/rules"), home),
        PathBuf::from("/home/op/notes/rules")
    );
    assert_eq!(
        orchestrator_rules_folder(Some("~/notes/rules"), home),
        PathBuf::from("/home/op/notes/rules")
    );
    for unset in [None, Some(""), Some("  ")] {
        assert_eq!(
            orchestrator_rules_folder(unset, home),
            PathBuf::from("/home/op/.local/share/dispatch/orchestrator-context")
        );
    }
}

/// NoFolderIsNormal.
#[test]
fn a_missing_folder_says_there_are_no_rules_yet_and_names_it() {
    let dir = folder();
    let missing = dir.path().join("nope");
    let text = epic_orchestrator_rules_text(&missing, EpicId(1), &BTreeSet::new());
    assert_eq!(
        text,
        format!(
            "The operator has no rules for orchestrators yet (folder {}).\n",
            missing.display()
        )
    );
}

/// WhatAnEpicOrchestratorLoads, RulesAreCitedByFileAndLine: general, epic, this_epic,
/// then the repo files by GitHub path; never board.md; lines numbered as in
/// their file; blank files skipped.
// obligation: surface-exposure.OrchestratorRulesLoading
#[test]
fn the_text_loads_shared_epic_specific_and_repo_rules_in_order_with_line_numbers() {
    let dir = folder();
    let f = dir.path();
    std::fs::create_dir_all(f.join("repos")).unwrap();
    std::fs::write(
        f.join("general.md"),
        "# General\n\n- Answer wrap-up with rebase\n",
    )
    .unwrap();
    std::fs::write(f.join("epic.md"), "- Never ask about X\n").unwrap();
    let epic = EpicId(0x0194ed5b_f38a_71a7_93fe_7d246f201bae);
    std::fs::create_dir(f.join("epics")).unwrap();
    std::fs::write(f.join(format!("epics/{epic}.md")), "- Just here\n").unwrap();
    std::fs::write(f.join("board.md"), "- board only\n").unwrap();
    std::fs::write(f.join("repos/zed__z.md"), "- z rule\n").unwrap();
    std::fs::write(f.join("repos/acme__a.md"), "- a rule\n").unwrap();
    std::fs::write(f.join("repos/other__o.md"), "- not this epic's\n").unwrap();
    std::fs::write(f.join("repos/acme__blank.md"), "\n  \n").unwrap();

    let text = epic_orchestrator_rules_text(f, epic, &paths(&["zed/z", "acme/a", "acme/blank"]));

    let shown = std::fs::canonicalize(f).unwrap();
    assert_eq!(
        text,
        format!(
            "The operator's rules for orchestrators, from {}. Each line carries its line number in \
             its file; cite a rule as <file>:<line> with its text quoted.\n\
             \ngeneral.md\n1: # General\n3: - Answer wrap-up with rebase\n\
             \nepic.md\n1: - Never ask about X\n\
             \nepics/0194ed5b-f38a-71a7-93fe-7d246f201bae.md\n1: - Just here\n\
             \nrepos/acme__a.md\n1: - a rule\n\
             \nrepos/zed__z.md\n1: - z rule\n",
            shown.display()
        )
    );
}

/// WhatTheBoardOrchestratorLoads: general, then board; never epic.md or a
/// repo file.
#[test]
fn the_board_orchestrators_text_loads_general_then_board() {
    let dir = folder();
    let f = dir.path();
    std::fs::create_dir_all(f.join("repos")).unwrap();
    std::fs::write(
        f.join("general.md"),
        "- everyone
",
    )
    .unwrap();
    std::fs::write(
        f.join("epic.md"),
        "- epics only
",
    )
    .unwrap();
    std::fs::write(
        f.join("board.md"),
        "- board only
",
    )
    .unwrap();
    std::fs::write(
        f.join("repos/acme__a.md"),
        "- a rule
",
    )
    .unwrap();

    let text = board_orchestrator_rules_text(f);

    let shown = std::fs::canonicalize(f).unwrap();
    assert_eq!(
        text,
        format!(
            "The operator's rules for orchestrators, from {}. Each line carries its line number in \
             its file; cite a rule as <file>:<line> with its text quoted.\n\
             \ngeneral.md\n1: - everyone\n\
             \nboard.md\n1: - board only\n",
            shown.display()
        )
    );
}

/// RuleWriteLandsInTheNamedFile: an append creates the folder and the file.
#[test]
fn an_append_creates_the_folder_and_adds_the_lines() {
    let dir = folder();
    let f = dir.path().join("rules");
    let path = write_rule(
        &f,
        &RulesFile::Repo(RepoFile::new("acme/a").unwrap()),
        "- one",
        None,
    )
    .unwrap();
    assert_eq!(
        path,
        std::fs::canonicalize(&f).unwrap().join("repos/acme__a.md")
    );
    write_rule(
        &f,
        &RulesFile::Repo(RepoFile::new("acme/a").unwrap()),
        "- two\n",
        None,
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(f.join("repos/acme__a.md")).unwrap(),
        "- one\n- two\n"
    );
}

/// An append to a file without a final newline starts a line of its own.
#[test]
fn an_append_starts_its_own_line() {
    let dir = folder();
    std::fs::write(dir.path().join("general.md"), "- old").unwrap();
    write_rule(dir.path(), &RulesFile::General, "- new", None).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("general.md")).unwrap(),
        "- old\n- new\n"
    );
}

#[test]
fn a_replace_changes_the_one_occurrence() {
    let dir = folder();
    std::fs::write(dir.path().join("epic.md"), "- a\n- answer wrap-up\n- c\n").unwrap();
    write_rule(
        dir.path(),
        &RulesFile::Epic,
        "- answer wrap-up with rebase",
        Some("- answer wrap-up"),
    )
    .unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("epic.md")).unwrap(),
        "- a\n- answer wrap-up with rebase\n- c\n"
    );
}

/// Empty lines with replaces remove the rule, and its line goes with it.
#[test]
fn an_empty_replace_removes_the_rule_and_its_line() {
    let dir = folder();
    std::fs::write(dir.path().join("epic.md"), "- a\n- b\n- c\n").unwrap();
    write_rule(dir.path(), &RulesFile::Epic, "", Some("- b")).unwrap();
    assert_eq!(
        std::fs::read_to_string(dir.path().join("epic.md")).unwrap(),
        "- a\n- c\n"
    );
}

#[test]
fn refusals_leave_the_file_as_it_was() {
    let dir = folder();
    let file = dir.path().join("epic.md");
    std::fs::write(&file, "- a\n- a\n").unwrap();

    let cases: Vec<(RulesFile, &str, Option<&str>)> = vec![
        (RulesFile::Epic, "", None),
        (RulesFile::Epic, "  \n", None),
        (RulesFile::Epic, "x", Some("")),
        (RulesFile::Epic, "x", Some("- missing")),
        (RulesFile::Epic, "x", Some("- a")),
        (RulesFile::Epic, "  ", Some("- a\n- a")),
        (RulesFile::Epic, "x", Some("- a\n")),
    ];
    for (target, lines, replaces) in cases {
        let got = write_rule(dir.path(), &target, lines, replaces);
        assert!(
            got.is_err(),
            "{target:?} {lines:?} {replaces:?} was not refused"
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "- a\n- a\n");
    }
}

/// RepoRulesNameTheirRepository: a repo file is built only from owner/repo.
#[test]
fn a_repo_file_needs_owner_slash_repo() {
    for bad in ["no-slash", "../etc", "a/b/c", "a/..", "/b"] {
        assert!(RepoFile::new(bad).is_err(), "{bad} was accepted");
    }
    assert_eq!(
        RulesFile::Repo(RepoFile::new("acme/api").unwrap()).relative(),
        "repos/acme__api.md"
    );
}

/// ProposeRuleChange: the write option shows the file's absolute path and
/// the change, as an add, a replace or a remove.
#[test]
fn a_change_renders_as_add_replace_or_remove() {
    let dir = folder();
    let f = dir.path();
    let abs = f.join("epic.md");
    let abs = abs.display();
    assert_eq!(
        render_change(f, &RulesFile::Epic, "- new\n", None),
        format!("In {abs}, add:\n    - new")
    );
    assert_eq!(
        render_change(f, &RulesFile::Epic, "- new", Some("- old")),
        format!("In {abs}, replace:\n    - old\nwith:\n    - new")
    );
    assert_eq!(
        render_change(f, &RulesFile::Epic, "", Some("- old")),
        format!("In {abs}, remove:\n    - old")
    );
}

/// A block's text cannot pass for a heading: two different changes never
/// render alike.
#[test]
fn different_changes_never_render_alike() {
    let dir = folder();
    let f = dir.path();
    let one = render_change(f, &RulesFile::Epic, "c", Some("a\nwith:\nb"));
    let two = render_change(f, &RulesFile::Epic, "b\nwith:\nc", Some("a"));
    assert_ne!(one, two);
}

#[test]
fn rule_write_counts_overlapping_starts_including_multibyte_text() {
    let dir = folder();
    let path = dir.path().join("epic.md");
    for (text, old, expected) in [("---", "--", 2), ("éééé", "éé", 3), ("ababa", "aba", 2)] {
        std::fs::write(&path, text).unwrap();
        for lines in ["new", ""] {
            let result = write_rule(dir.path(), &RulesFile::Epic, lines, Some(old));
            assert!(
                matches!(result, Err(RuleWriteError::SeveralMatches { count, .. }) if count == expected),
                "{result:?}"
            );
            assert_eq!(std::fs::read_to_string(&path).unwrap(), text);
        }
    }
}

#[test]
fn rule_write_shows_significant_spaces_without_confusing_literal_escapes() {
    let dir = folder();
    let show = |s| render_change(dir.path(), &RulesFile::Epic, s, None);
    assert_eq!(show("one \n\n"), show("one "));
    assert_eq!(show("one ").trim(), show("one "));
    assert!(show("one ").contains(r"one\u{20}"));
    assert_ne!(show("one "), show(r"one\u{20}"));
    assert_ne!(show("one\t"), show(r"one\t"));
    assert_ne!(show("one \ntwo"), show("one\ntwo"));
}

#[test]
fn rule_write_recovers_a_prepared_edit_on_either_side_of_the_rename() {
    for landed in [false, true] {
        let dir = folder();
        let folder = dir.path();
        let path = folder.join("general.md");
        let journal = folder.join(".dispatch-rule-writes/7-0.json");
        std::fs::create_dir(journal.parent().unwrap()).unwrap();
        let file = RulesFile::General;
        let record = Publication {
            change: fingerprint(&render_change(folder, &file, "one", None)),
            before: None,
            after: fingerprint("one\n"),
            published: false,
        };
        record.save(&journal).unwrap();
        if landed {
            std::fs::write(&path, "one\n").unwrap();
        }
        let write =
            |lines| super::write_rule(folder, &file, lines, None, 7, chrono::DateTime::UNIX_EPOCH);
        assert!(write("different").is_err());
        drop(write("one").unwrap());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
        let saved: Publication = serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
        assert!(saved.published);
        std::fs::write(&journal, "{").unwrap();
        assert!(write("one").is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "one\n");
    }
}
