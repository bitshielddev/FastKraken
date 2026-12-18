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
        "Links to files and headings open inside Reader. Click one, or press N until it is outlined and then Return. Back, or Esc, returns you to the paragraph you left. With nothing to go back to, Esc closes Reader, and ⌘W closes it at any time. While a walkthrough is being written, Esc leads back to it instead.",
    ),
    (
        "Where you were",
        "Open the same branch, commit or selection again and you carry on from the same file, chapter and line. Files and chapters you have opened have a tick. Your choices under Aa are kept for every repository, and do not change the ordinary diff.",
    ),
    (
        "Have the changes explained",
        "Choose Create walkthrough… in Reader to have an OpenAI model write an article about the changes, with numbered references that open what each claim rests on. A preview shows every message and file that would be sent. Untick what should stay here, and read the exact text before you decide. Choose HTML for an article laid out with steps, comparisons and excerpts, or Markdown for a plain one. Nothing from your repository is sent until you choose Generate walkthrough.",
    ),
    (
        "Two ways to connect",
        "Continue with ChatGPT signs you in with your browser and uses your ChatGPT plan. Set up API key uses a key from platform.openai.com, or from a service that offers OpenAI's models at its own endpoint. Choose one for each repository. FastKraken never switches to the other by itself. Choose the model under Model in the preview. Each connection remembers its own.",
    ),
    (
        "Who pays, and limits",
        "With a ChatGPT plan, a walkthrough counts toward the plan's limits, or uses your ChatGPT credits if you allow that in ChatGPT. Manage usage opens the page that shows what is used. With an API key, the organization that owns the key pays for every token sent and received, and no ChatGPT plan covers it. When a limit is reached FastKraken says so, and asks nothing again by itself.",
    ),
    (
        "What leaves this computer",
        "What is ticked in the preview: commit messages, file names, changed lines and the lines around them. The names of the branches being compared, the numbers of commits and files, and any note in the preview always go with it. FastKraken adds no authors, dates or commit IDs, no uncommitted changes, and not where the repository is. It asks OpenAI not to store the response for later retrieval. OpenAI's own terms say what else it may keep, and for how long.",
    ),
    (
        "While it is written",
        "Writing can take a few minutes. Read on, or work in another tab. The article opens once it is whole and its references have been checked. It stays under Chapters, where you switch between Original commits and AI walkthrough. Cancel stops it at once, and so does closing Reader or opening other changes in it. What OpenAI had already written may still count toward your usage. The article is kept until you close Reader, and is not saved.",
    ),
    (
        "Disconnect",
        "Open Preferences and choose OpenAI to disconnect a ChatGPT account or remove a key. The sign-in or key is deleted from where your passwords are kept. FastKraken then asks, in each repository that used it, what to use instead.",
    ),
    (
        "What stays here",
        "Without a walkthrough, Reader only reads what is already in your clone. It never fetches, pushes or changes anything, and a web link opens only when you choose Open in browser. FastKraken remembers where you were, but not the text you read.",
    ),
];
