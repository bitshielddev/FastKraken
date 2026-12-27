use crate::reader::Task;

pub(super) struct Wording {
    pub(super) button: &'static str,
    pub(super) cancelled: &'static str,
    pub(super) stopped: &'static str,
    pub(super) unread: &'static str,
    pub(super) declined: &'static str,
    pub(super) avoid: &'static str,
    pub(super) unfinished: &'static str,
    pub(super) cut_off: &'static str,
    pub(super) shorter: &'static str,
    pub(super) filtered: &'static str,
    pub(super) grew: &'static str,
    pub(super) longest: &'static str,
    pub(super) briefer: &'static str,
    pub(super) nothing: &'static str,
    pub(super) lighten: &'static str,
    pub(super) able: &'static str,
    pub(super) with_plan: &'static str,
    pub(super) doing: &'static str,
    pub(super) barred: &'static str,
}

const WALKTHROUGH: Wording = Wording {
    button: "Generate walkthrough",
    cancelled: "The walkthrough was cancelled.",
    stopped: "The article stopped before its end, so it is not shown.",
    unread: "so no article can be shown",
    declined: "declined to write about these changes",
    avoid: "Untick what may have caused it",
    unfinished: "The article was not finished.",
    cut_off: "The article was cut off, because the answer reached the longest one allowed. It is not shown.",
    shorter: "Write about fewer commits, or untick some of it.",
    filtered: "stopped the article before its end",
    grew: "The article grew past",
    longest: "the longest FastKraken shows",
    briefer: "Another model may keep to the length it is asked for.",
    nothing: "so no walkthrough was written",
    lighten: "Untick some of it, read fewer commits, or choose another model.",
    able: "can write a walkthrough",
    with_plan: "write this with a ChatGPT plan",
    doing: "write the walkthrough",
    barred: "may not ask for a walkthrough",
};

const SPLIT: Wording = Wording {
    button: "Plan the split",
    cancelled: "Planning the split was cancelled.",
    stopped: "The plan stopped before its end, so it cannot be used.",
    unread: "so there is no plan to use",
    declined: "declined to plan a split of these changes",
    avoid: "Send what may have caused it by name only",
    unfinished: "The plan was not finished.",
    cut_off: "The plan was cut off, because the answer reached the longest one allowed. It cannot be used.",
    shorter: "Send more files by name only.",
    filtered: "stopped the plan before its end",
    grew: "The plan grew past",
    longest: "the longest FastKraken reads",
    briefer: "Another model may answer in fewer words.",
    nothing: "so no split was planned",
    lighten: "Send more files by name only, or choose another model.",
    able: "can plan a split",
    with_plan: "plan a split with a ChatGPT plan",
    doing: "plan the split",
    barred: "may not ask for a split to be planned",
};

pub(super) fn of(task: Task) -> &'static Wording {
    match task {
        Task::Walkthrough => &WALKTHROUGH,
        Task::Split => &SPLIT,
    }
}
