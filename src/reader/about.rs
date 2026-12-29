pub(crate) const HELP: &[(&str, &str)] = &[
    (
        "Open it",
        "Choose Read current branch or Compare branches… from the Reader menu in the toolbar. You can also choose Read changes locally from a local branch's menu or a push notice. Reading works offline without an AI account.",
    ),
    (
        "Read selected commits",
        "Click a commit in the graph and choose Read commit. To read a range, click the first commit, then Shift-click the last. Use ⌘-click to pick individual commits. Choose Read selected commits in the right panel or the Reader menu. Leave Uncommitted changes out of the selection.",
    ),
    (
        "Files",
        "All changes shows every file as it is at the end, with marks beside what changed. Choose a commit in the list to read its part alone. Switch to Diff to see old and new text together. A Markdown document is laid out for reading, and Source shows it as written. Before the tip, beside a file's name, means that you are reading it as an earlier commit left it.",
    ),
    (
        "Compare with…",
        "Reader shows what your branch adds to its suggested pull request target. Choose Compare with… to pick another branch, a tag or an earlier commit, especially if there are no commits to read. Reader remembers your place for each. If you're already comparing local branches, choose Open in Reader under Since they diverged.",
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
        "Open the same branch, commit or selection again and you carry on from the same file, chapter and line. Files and chapters you have opened have a tick. A walkthrough of them that was saved is there again too, open at the paragraph you were reading. Your choices under Aa are kept for every repository, and do not change the ordinary diff.",
    ),
    (
        "Have the changes explained",
        "Choose Create AI walkthrough… in Reader (AI walkthrough… in a narrow window). A model explains the changes in an article with numbered references to the source. Choose HTML for an article laid out with steps, comparisons and excerpts, or Markdown for a plain one. Under How it is written, choose between agents and one request. Nothing from your repository is sent until you choose Generate walkthrough.",
    ),
    (
        "Agents, through Pi",
        "Agents read the change in pieces, up to 10,000 files. Of long recorded data and lock files they get the first pages, and open more when they need to. A large change is shared out to several, who leave notes. One writes the article, and another checks it against the code before you see it. They run in Pi, a free program from pi.dev, and use the plan or key you sign in with there. Install it, start pi once in Terminal and choose /login. Each run has a cap, and the end of the article says what was read, what was not, and what was used. This takes longer and uses more than one request.",
    ),
    (
        "One request",
        "Everything goes to the model at once. Choose Connect OpenAI… if you need a connection. Untick anything you want to keep private, then choose Read the exact text to check the request. Reader suggests a limit of 300 changed files. Choose Change file limit… in the preview, or open Preferences → OpenAI and set Maximum changed files. A change that is still too large for one request can be written by agents.",
    ),
    (
        "Two ways to connect",
        "For one request, Continue with ChatGPT signs you in with your browser and uses your ChatGPT plan. Set up API key uses a key from platform.openai.com, or from a service that offers OpenAI's models at its own endpoint. Choose one for each repository. FastKraken never switches to the other by itself. Choose the model under Model in the preview. Each connection remembers its own.",
    ),
    (
        "Who pays, and limits",
        "With a ChatGPT plan, a walkthrough or a plan for a split counts toward the plan's limits, or uses your ChatGPT credits if you allow that in ChatGPT. Manage usage opens the page that shows what is used. With an API key, the organization that owns the key pays for every token sent and received, and no ChatGPT plan covers it. Agents count toward the plan or key that Pi is signed in with. When a limit is reached FastKraken says so, and asks nothing again by itself.",
    ),
    (
        "What leaves this computer",
        "With one request, what is ticked in the preview: commit messages, file names, changed lines and the lines around them. With agents, the same for the whole change, and any other file of the project as it was before or after it, when they open one to understand the change. What may hold a secret is marked and stays out unless you tick it, but no check finds everything. The names of the branches being compared, the numbers of commits and files, and any note in the preview always go with it. FastKraken adds no authors, dates or commit IDs, no uncommitted changes, and not where the repository is. It asks OpenAI not to store the response for later retrieval. OpenAI's own terms say what else it may keep, and for how long.",
    ),
    (
        "While it is written",
        "Writing can take a few minutes. Read on, close Reader, open other changes or work in another tab. FastKraken tells you when the article is whole and its references have been checked. It stays under Chapters, where you switch between Original commits and AI walkthrough. Cancel stops it at once. Closing the repository's tab or quitting FastKraken stops it too, and asks you first. What the service had already written may still count toward your usage.",
    ),
    (
        "Saved walkthroughs",
        "Every finished article is saved on this computer, outside the repository. Open the same changes in Reader and it is there again, marked if the commits have changed since. Choose Saved walkthroughs… from the Reader menu to see all of them for this repository, and to open or delete them. Generating again keeps the earlier article in that list. The files quote your code and are not encrypted, but only your user account can read them. They stay until you delete them. If you move the repository to another folder, its articles are no longer listed.",
    ),
    (
        "Disconnect",
        "Open Preferences and choose OpenAI to disconnect a ChatGPT account or remove a key. The sign-in or key is deleted from where your passwords are kept. FastKraken then asks, in each repository that used it, what to use instead.",
    ),
    (
        "Split a commit with AI",
        "Choose Split commit with AI… from the menu of a commit on the checked-out branch. An OpenAI model proposes how to group its changes into smaller commits, and writes their messages. A page opens first and shows what would be sent: for each file its changed lines and the lines around them, its name only, or nothing. The original message goes too if you leave it ticked, and so do a few counts. Lines that name people stay out. Nothing is sent until you choose Plan the split. FastKraken makes the commits itself, after you have reviewed the plan, and nothing changes before that. Splitting can be undone like any other change to the history.",
    ),
    (
        "What stays here",
        "Without a walkthrough, Reader only reads what is already in your clone. It never fetches, pushes or changes anything, and a web link opens only when you choose Open in browser. FastKraken remembers where you were, but not the text you read. Only walkthroughs are saved whole.",
    ),
];
