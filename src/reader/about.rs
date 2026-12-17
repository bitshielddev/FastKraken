pub(crate) const HELP: &[(&str, &str)] = &[
    (
        "Open it",
        "Choose Read changes locally from a branch's menu to read everything on it that its target does not have. Choose Read commit on any commit, or pick several commits in the graph and choose Read selected commits. After a push, its notice offers the same thing.",
    ),
    (
        "Files",
        "All changes shows every file as it is at the end, with marks beside what changed. Choose a commit in the list to read its part alone. Switch to Diff to see old and new text together. A Markdown document is laid out for reading, and Source shows it as written. Before the tip, beside a file's name, means that you are reading it as an earlier commit left it.",
    ),
    (
        "Compare with…",
        "A branch is compared with the one its pull request would go to. Choose Compare with… to read it against another branch, a tag or a commit. Reader remembers your place for each.",
    ),
    (
        "Chapters",
        "One chapter for each commit, oldest first, with its whole message and the files it changes. Choose a file's name to show or hide what changed in it. Read the file and Read the diff open it in Files as that commit left it. Contents, the list button at the left, shows every chapter.",
    ),
    (
        "Aa and Focus",
        "Aa sets the type size, line wrapping, line numbers, the marks beside changes, how much of a diff or message is shown, and the column of commits and files. Focus hides everything but the text, and F brings it all back.",
    ),
    (
        "Links, and the way back",
        "Links to files and headings open inside Reader. Click one, or press N until it is outlined and then Return. Back, or Esc, returns you to the paragraph you left. With nothing to go back to, Esc closes Reader, and ⌘W closes it at any time.",
    ),
    (
        "Where you were",
        "Open the same branch, commit or selection again and you carry on from the same file, chapter and line. Files and chapters you have opened have a tick. Your choices under Aa are kept for every repository, and do not change the ordinary diff.",
    ),
    (
        "What stays here",
        "Reader only reads what is already in your clone. It never fetches, pushes or changes anything, and a web link opens only when you choose Open in browser. FastKraken remembers where you were, but not the text you read.",
    ),
];
