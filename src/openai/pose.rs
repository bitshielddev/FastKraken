use super::{
    Page, Shared, Trouble, Who,
    office::{Connection, Health, Office, unusable},
    trouble::{Kind, Said},
    wire::denied,
};
use crate::{Tab, reader::Means};
use gpui::{BorrowAppContext, Context};
use std::{path::PathBuf, sync::Arc};

fn made(id: &str, means: Means, name: &str, health: Health) -> Connection {
    let ending = (means == Means::Key).then(|| "4c7e".to_owned());
    Connection { id: id.to_owned(), means, name: name.to_owned(), health, client: None, subject: None, email: None, ending }
}

fn said(status: u16, code: &str, message: &str) -> Said {
    Said { status, code: Some(code.to_owned()), message: Some(message.to_owned()), request: Some("req_4f19c2".to_owned()) }
}

pub(crate) fn pose(tab: &mut Tab, what: &str, cx: &mut Context<Tab>) {
    let health = match what {
        "ended" => Health::Over,
        "leaving" => Health::Leaving,
        "noplan" => Health::NoPlan,
        _ => Health::Ready,
    };
    let more = if what == "many" { 6 } else { 0 };
    let mut everything = vec![
        made("plan", Means::Plan, "lena@example.com", health),
        made("key", Means::Key, "Work", Health::Ready),
        made("old", Means::Plan, "orchard@example.com", Health::SignedOut),
    ];
    everything.extend((1..=more).map(|at| made(&format!("key-{at}"), Means::Key, &format!("Project {at}"), Health::Ready)));
    let directory = tab.repo.as_ref().map_or_else(PathBuf::new, |repo| repo.common_dir().to_owned());
    let (connections, chosen) = match what {
        "first" | "waiting" | "declined" | "signature" => (Vec::new(), None),
        "key" => (everything, Some("key")),
        _ => (everything, Some("plan")),
    };
    cx.set_global(Shared(Arc::new(Office::posed(connections, &directory, chosen))));
    tab.ui.reader.offer();
    super::attach(tab, cx);
    let new = Who::New { client: None };
    let unchecked = |status, code, message| Page::Unchecked(denied(Means::Plan, &said(status, code, message)), "lena@example.com".to_owned());
    let page = match what {
        "first" | "choose" | "many" | "ended" | "leaving" => Page::Choose,
        "waiting" => Page::Waiting("https://auth.openai.com/".to_owned()),
        "welcome" => Page::Welcome,
        "keyform" => Page::Key { replaced: None, saving: false, told: None },
        "declined" => {
            let what = "The sign-in was turned down on OpenAI's page, so FastKraken is not connected.";
            Page::Failed(Trouble::new(Kind::Declined, what, "If that was not what you meant, try again and allow FastKraken to use your plan. An OpenAI API key works too.").answered("OpenAI's page answered access_denied."), new)
        }
        "noplan" => {
            let lena = made("plan", Means::Plan, "lena@example.com", Health::NoPlan);
            Page::Failed(unusable(&lena).answered("OpenAI allowed only: openid, profile, email. FastKraken needs chatgpt.tokens.use.direct."), new)
        }
        "registration" => unchecked(403, "chatpass_v2_scope_not_authorized", "The token does not carry the required scope."),
        "unchecked" => unchecked(403, "unsupported_region", "This region is not served."),
        "barred" => Page::Failed(denied(Means::Plan, &said(403, "subscription_sharing_user_not_eligible", "The user is not eligible.")), new),
        "limit" => unchecked(429, "subscription_sharing_usage_limit_exceeded", "The usage limit was reached."),
        _ => Page::Closed,
    };
    tab.ui.openai.directory = Some(directory);
    tab.ui.openai.page = page;
    cx.update_global::<Shared, _>(|_, _| {});
}
