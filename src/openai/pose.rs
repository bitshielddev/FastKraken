use super::{
    Page, Shared, Trouble, Who,
    courier::told,
    generate::{Asked, interrupted, refused},
    office::{Connection, Health, Office, unusable},
    trouble::{Kind, Said},
    wire::denied,
};
use crate::{
    Tab,
    reader::{Means, Model, Shape, Task, Told},
};
use gpui::{BorrowAppContext, Context};
use std::{path::PathBuf, sync::Arc};

fn made(id: &str, means: Means, name: &str, health: Health) -> Connection {
    let ending = (means == Means::Key).then(|| "4c7e".to_owned());
    Connection { id: id.to_owned(), means, name: name.to_owned(), health, client: None, subject: None, email: None, ending, model: None, endpoint: None }
}

fn said(status: u16, code: &str, message: &str) -> Said {
    Said { status, code: Some(code.to_owned()), message: Some(message.to_owned()), param: None, request: Some("req_4f19c2".to_owned()), who: None }
}

pub(crate) fn posed_refusal(what: &str) -> Option<Told> {
    let (status, code, message) = match what {
        "limit" => (429, "subscription_sharing_usage_limit_exceeded", "The usage limit was reached."),
        "funds" => (429, "credit_balance_exhausted", "You exceeded your current quota."),
        "spend" => (429, "project_spend_limit_exceeded", "The project reached its limit."),
        "busy" => (429, "rate_limit_exceeded", "Rate limit reached."),
        "model" => (404, "model_not_found", "The model does not exist or you do not have access to it."),
        "large" => (400, "context_length_exceeded", "Your input exceeds the context window of this model."),
        "ended" => (401, "invalid_token", "The token is not valid."),
        "denied" => (403, "insufficient_permissions", "You have insufficient permissions for this operation."),
        "cut" => return Some(told(&interrupted(Task::Walkthrough, 1, "The connection ended early.", "OpenAI"))),
        _ => return None,
    };
    let means = if matches!(what, "funds" | "spend" | "denied") { Means::Key } else { Means::Plan };
    let model = Model { slug: "rehearsal-large".to_owned(), name: "Rehearsal Large".to_owned() };
    let asked = Asked { means, bearer: "", model: &model, instruction: "", input: "", longest: 0, task: Task::Walkthrough, shape: Shape::Free };
    Some(told(&refused(&asked, &said(status, code, message), None)))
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
    super::attach(tab, cx);
    let new = Who::New { client: None };
    let unchecked = |status, code, message| Page::Unchecked(denied(Means::Plan, &said(status, code, message)), "lena@example.com".to_owned());
    let page = match what {
        "first" | "choose" | "many" | "ended" | "leaving" => Page::Choose,
        "waiting" => Page::Waiting("https://auth.openai.com/".to_owned()),
        "welcome" => Page::Welcome,
        "keyform" | "keyelsewhere" => Page::Key { replaced: None, saving: false, told: None },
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
    if what == "keyelsewhere" {
        tab.ui.openai.name.update(cx, |field, cx| field.set_text("Work", cx));
        tab.ui.openai.endpoint.update(cx, |field, cx| field.set_text("https://models.example.com/v1", cx));
    }
    cx.update_global::<Shared, _>(|_, _| {});
}
