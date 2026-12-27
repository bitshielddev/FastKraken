use super::{asking::{asking, at}, *};
use crate::{
    reader::{Account, Limits, LIMITS, Means, Offer, Rehearsal, Sending},
    split::{
        asking::{Asking, State},
        proposal::Proposal,
        proposal::flagged,
        proposal_page::{Row, facts, noted, people, rows, sends, standing, tip, trimmed},
    },
};

fn page(asking: Asking, account: Option<Account>) -> Proposal {
    let seen = asking.source().seen.clone();
    Proposal::new(asking, seen, account.ok_or_else(|| "No account is connected.".to_owned()), Offer::default(), true)
}

fn trail(f: &Fixture) -> String {
    put(f, "camp.txt", numbered(0, 60));
    put(f, "logo.png", b"\0\x01");
    save(f, "Begin");
    put(f, "camp.txt", edited());
    put(f, "logo.png", b"\0\x02");
    put(f, "keys.txt", format!("one\ntwo = {}\n", ["gh", "p_", "0123456789abcdefABCDEF0123456789abcd"].concat()));
    put(f, "tent.txt", "tent\n");
    f.git(&["add", "--all"]);
    f.git(&["commit", "-qm", "Move the camp\n\nReviewed-by: Lena <lena@example.invalid>\nReviewed-by: Omar <omar@example.invalid>"]);
    oid(f, "HEAD")
}

#[test]
fn the_page_counts_files_by_how_much_of_them_is_sent_and_says_who_is_left_out() {
    let f = Fixture::new();
    let commit = trail(&f);
    let mut asking = asking(&f, &commit);
    asking.set(at(&asking, "tent.txt"), State::Hidden);
    let page = page(asking, Some(Rehearsal::pretend(Means::Key)));
    assert!(sends(&page).starts_with("1 file in full, 2 by name only and 1 hidden. "), "{}", sends(&page));
    assert_eq!(people(&page).as_deref(), Some("2 lines that name people are not sent. FastKraken puts them on the new commits."));
    let facts = facts(&page);
    assert_eq!(facts.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["Sends", "To", "Model", "Paid by", "Left out", "Settings"]);
    assert_eq!(facts[0].1[1], "The name of every file is sent too, unless the file is hidden.");
    assert_eq!(facts[4].1[0], "2 lines that name people and 1 hidden file.");
    assert!(!facts[4].1.join(" ").contains("sent"), "{:?}", facts[4]);
    let settings = &facts[5].1[0];
    assert!(settings.contains("stop at a set length") && settings.contains("sent once more without it"), "{settings}");
}

#[test]
fn a_page_for_a_service_that_refused_the_form_does_not_say_that_it_is_sent() {
    let f = Fixture::new();
    let commit = trail(&f);
    let mut page = page(asking(&f, &commit), Some(Rehearsal::pretend(Means::Plan)));
    let before = page.tally().bytes;
    assert!(page.asking().outgoing().whole().contains("additionalProperties"));
    page.charge(Ok(Rehearsal::pretend(Means::Plan)), Offer { formless: true, ..Offer::default() });
    assert!(page.tally().bytes < before && !page.asking().outgoing().whole().contains("additionalProperties"));
    let settings = facts(&page).pop().unwrap().1.remove(0);
    assert!(settings.contains("did not accept the setting for the form") && !settings.contains("once more"), "{settings}");
}

#[test]
fn a_file_that_cannot_be_sent_in_full_says_why_even_when_it_may_hold_a_secret() {
    let f = Fixture::new();
    put(&f, ".env", "HARBOUR=quiet\n");
    save(&f, "Begin");
    let commit = trail(&f);
    f.git(&["rm", "-q", ".env"]);
    f.git(&["commit", "-q", "--amend", "--no-edit"]);
    let asking = asking(&f, &oid(&f, "HEAD"));
    assert_ne!(commit, oid(&f, "HEAD"));
    let (gone, keys) = (at(&asking, ".env"), at(&asking, "keys.txt"));
    let page = page(asking, None);
    let entry = |file: usize| &page.asking().material().files[file];
    assert_eq!(noted(entry(gone)).as_deref(), Some("Deleted, so there are no new lines to show"));
    assert!(noted(entry(keys)).unwrap().starts_with("Looks like a GitHub token"));
    assert_eq!(flagged(&page), 2);
    let tip = tip(&page, gone);
    assert!(tip.contains("May be a file that holds credentials. Its lines are not sent.") && tip.contains("Deleted, so") && !tip.contains("Full text"), "{tip}");
}

#[test]
fn files_that_may_hold_a_secret_come_first_and_those_that_cannot_be_shown_last() {
    let f = Fixture::new();
    let commit = trail(&f);
    let asking = asking(&f, &commit);
    let material = asking.material();
    let listed = rows(material).into_iter().map(|row| match row {
        Row::Heading(text) => format!("# {text}"),
        Row::File(file) => material.files[file].path.display().to_string(),
    });
    assert_eq!(listed.collect::<Vec<_>>(), ["# May hold a secret", "keys.txt", "# Files", "camp.txt", "tent.txt", "# Cannot be sent in full", "logo.png"]);
    let keys = at(&asking, "keys.txt");
    assert!(tip(&page(asking, None), keys).contains("line 2. Its lines are sent only if you choose Full text."));
}

#[test]
fn the_button_waits_for_a_connection_a_model_and_something_to_split() {
    let f = Fixture::new();
    let commit = trail(&f);
    let asking = asking(&f, &commit);
    let mut page = page(asking, None);
    assert!(!page.ready());
    assert_eq!(standing(&page, &LIMITS, None), "Choose a connection to go on. Connecting sends nothing from this repository.");
    page.charge(Ok(Account { model: None, ..Rehearsal::pretend(Means::Plan) }), Offer::default());
    page.reconsider();
    assert!(!page.ready());
    assert_eq!(standing(&page, &LIMITS, None), "Choose the model that plans the split first.");
    page.charge(Ok(Rehearsal::pretend(Means::Plan)), Offer::default());
    page.reconsider();
    assert!(page.ready());
    assert!(standing(&page, &LIMITS, None).ends_with("to Rehearsal, signed in as lena@example.com, for Rehearsal Large."), "{}", standing(&page, &LIMITS, None));
    assert_eq!(standing(&page, &LIMITS, Some("Finish the merge first".to_owned())), "Finish the merge first");
    for file in 0..3 {
        page.asking.set(file, State::Hidden);
    }
    page.reconsider();
    assert!(!page.ready() && standing(&page, &LIMITS, None).contains("only one change"));
}

#[test]
fn a_changed_choice_keeps_what_was_said_about_the_last_request() {
    let f = Fixture::new();
    let commit = trail(&f);
    let mut page = page(asking(&f, &commit), Some(Rehearsal::pretend(Means::Plan)));
    (page.sending, page.whole) = (Sending::Failed, Some("One idea.".to_owned()));
    page.say("The answer was cut short.".to_owned());
    assert!(page.told().is_some() && page.whole().is_none() && page.ready());
    page.reconsider();
    assert_eq!((page.told().map(|told| told.text.as_str()), page.sending(), page.ready()), (Some("The answer was cut short."), Sending::Failed, true));
}

#[test]
fn a_commit_too_large_for_one_request_names_what_was_cut_to_a_name() {
    let f = Fixture::new();
    put(&f, "camp.txt", "begin\n");
    save(&f, "Begin");
    put(&f, "long.txt", numbered(0, 460));
    put(&f, "short.txt", numbered(0, 420));
    let commit = save(&f, "Write a lot");
    let limits = Limits { request: 12_000, ..LIMITS };
    let asking = Asking::new(opened(&f.repo, &commit), &limits);
    let long = at(&asking, "long.txt");
    assert_eq!(trimmed(&page(asking.clone(), None)).as_deref(), Some("To fit one request, long.txt started by name only, so it goes into one commit as a whole. You can send it in full in place of others."));
    let mut page = page(asking, Some(Rehearsal::pretend(Means::Plan)));
    let before = facts(&page)[0].1.len();
    page.asking.set(long, State::Full);
    page.reconsider();
    assert_eq!(facts(&page)[0].1.len(), before, "a choice in the list adds and removes no sentence above it");
    assert!(!page.ready() && !page.readable());
    assert!(standing(&page, &limits, None).contains("The largest: long.txt"), "{}", standing(&page, &limits, None));
}
