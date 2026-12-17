pub(crate) const HELP: &[(&str, &str)] = &[
    (
        "Open it",
        "Choose Read changes locally from a branch's menu to read everything on it that its target does not have. Choose Read commit on any commit, or pick several commits in the graph and choose Read selected commits. After a push, its notice offers the same thing.",
    ),
    (
        "Files",
        "All changes shows every file as it is at the end, with marks beside what changed. Choose a commit in the list to read its part alone. Switch to Diff to see old and new text together. A Markdown document is laid out for reading, and Source shows it as written.",
    ),
    (
        "Chapters",
        "One chapter for each commit, oldest first, with its whole message and the files it changes. Choose a file's name to show or hide what changed in it. Read the file and Read the diff open it in Files as that commit left it.",
    ),
    (
        "Links, and the way back",
        "Links to files and headings open inside Reader. Back, or Esc, returns you to the paragraph you left. With nothing to go back to, Esc closes Reader, and ⌘W closes it at any time.",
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
