use html5ever::{
    Attribute, LocalName, Namespace, ParseOpts, QualName,
    interface::{ElemName, ElementFlags, NodeOrText, QuirksMode, TreeSink},
    ns, parse_document,
    tendril::{StrTendril, TendrilSink},
};
use std::{
    borrow::Cow,
    cell::{Cell, RefCell},
};

pub(super) const NODES: usize = 20_000;
pub(super) const DEPTH: usize = 48;
const TAGS: usize = 12_000;
const KEPT: &[&str] = &["class", "source", "data-source", "ref", "href", "start"];

const FORBIDDEN: &[&str] = &[
    "applet", "area", "audio", "base", "button", "canvas", "datalist", "dialog", "embed", "fieldset", "form", "frame", "frameset", "head", "iframe",
    "img", "input", "link", "map", "math", "meta", "meter", "noembed", "noframes", "noscript", "object", "optgroup", "option", "param", "picture",
    "plaintext", "portal", "progress", "script", "select", "source", "style", "svg", "template", "textarea", "title", "track", "video", "xmp",
];

#[derive(Debug)]
pub(super) enum Node {
    Element { name: String, attributes: Vec<(String, String)>, children: Vec<usize> },
    Text(String),
    Nothing,
}

#[derive(Debug)]
pub(super) struct Tree {
    nodes: Vec<Node>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Large;

impl Tree {
    pub(super) fn node(&self, at: usize) -> &Node {
        self.nodes.get(at).unwrap_or(&Node::Nothing)
    }

    pub(super) fn children(&self, at: usize) -> &[usize] {
        if let Node::Element { children, .. } = self.node(at) { children } else { &[] }
    }

    pub(super) fn name(&self, at: usize) -> &str {
        if let Node::Element { name, .. } = self.node(at) { name } else { "" }
    }

    pub(super) fn attribute(&self, at: usize, wanted: &str) -> Option<&str> {
        let Node::Element { attributes, .. } = self.node(at) else { return None };
        attributes.iter().find(|(name, _)| name == wanted).map(|(_, value)| value.as_str())
    }

    pub(super) fn classes(&self, at: usize) -> Vec<String> {
        let names = self.attribute(at, "class").unwrap_or_default().split_whitespace();
        names.map(|name| name.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()).collect()
    }

    pub(super) fn find(&self, from: usize, wanted: &str) -> Option<usize> {
        let mut held = vec![from];
        while let Some(at) = held.pop() {
            if self.name(at) == wanted {
                return Some(at);
            }
            held.extend(self.children(at).iter().rev());
        }
        None
    }

    pub(super) fn text(&self, from: usize) -> String {
        let (mut text, mut held) = (String::new(), vec![from]);
        while let Some(at) = held.pop() {
            match self.node(at) {
                Node::Text(part) => text.push_str(part),
                Node::Element { name, .. } if name == "br" => text.push('\n'),
                _ => held.extend(self.children(at).iter().rev()),
            }
        }
        text
    }
}

#[derive(Clone, Debug)]
struct Named(QualName);

impl ElemName for Named {
    fn ns(&self) -> &Namespace {
        &self.0.ns
    }

    fn local_name(&self) -> &LocalName {
        &self.0.local
    }
}

struct Held {
    name: Option<Named>,
    parent: Option<usize>,
    node: Node,
}

#[derive(Default)]
struct Sink {
    held: RefCell<Vec<Held>>,
    large: Cell<bool>,
}

impl Sink {
    fn new() -> Self {
        let sink = Self::default();
        sink.hold(None, Node::Element { name: String::new(), attributes: Vec::new(), children: Vec::new() });
        sink
    }

    fn hold(&self, name: Option<Named>, node: Node) -> usize {
        let mut held = self.held.borrow_mut();
        self.large.set(self.large.get() || held.len() >= NODES);
        held.push(Held { name, parent: None, node });
        held.len() - 1
    }

    fn detach(&self, at: usize) {
        let mut held = self.held.borrow_mut();
        if let Some(parent) = held[at].parent.take()
            && let Node::Element { children, .. } = &mut held[parent].node
        {
            children.retain(|child| *child != at);
        }
    }

    fn insert(&self, parent: usize, before: Option<usize>, new: NodeOrText<usize>) {
        let place = |held: &[Held]| {
            let Node::Element { children, .. } = &held[parent].node else { return 0 };
            before.and_then(|before| children.iter().position(|child| *child == before)).unwrap_or(children.len())
        };
        let node = match new {
            NodeOrText::AppendNode(node) => {
                self.detach(node);
                node
            }
            NodeOrText::AppendText(text) => {
                let mut held = self.held.borrow_mut();
                let at = place(&held);
                let last = at.checked_sub(1).and_then(|at| if let Node::Element { children, .. } = &held[parent].node { children.get(at).copied() } else { None });
                if let Some(Node::Text(written)) = last.map(|last| &mut held[last].node) {
                    written.push_str(&text);
                    return;
                }
                drop(held);
                self.hold(None, Node::Text(text.to_string()))
            }
        };
        let mut held = self.held.borrow_mut();
        let at = place(&held);
        held[node].parent = Some(parent);
        if let Node::Element { children, .. } = &mut held[parent].node {
            children.insert(at, node);
        }
    }
}

impl TreeSink for Sink {
    type Handle = usize;
    type Output = Result<Tree, Large>;
    type ElemName<'a> = Named;

    fn finish(self) -> Self::Output {
        if self.large.get() {
            return Err(Large);
        }
        Ok(Tree { nodes: self.held.into_inner().into_iter().map(|held| held.node).collect() })
    }

    fn parse_error(&self, _: Cow<'static, str>) {}

    fn get_document(&self) -> usize {
        0
    }

    fn elem_name<'a>(&'a self, target: &'a usize) -> Named {
        let held = self.held.borrow();
        held[*target].name.clone().unwrap_or_else(|| Named(QualName::new(None, ns!(html), LocalName::from("div"))))
    }

    fn create_element(&self, name: QualName, attributes: Vec<Attribute>, _: ElementFlags) -> usize {
        let local = name.local.to_string();
        let node = if name.ns != ns!(html) || FORBIDDEN.contains(&local.as_str()) {
            Node::Nothing
        } else {
            let kept = attributes.into_iter().filter(|held| KEPT.contains(&&*held.name.local));
            let attributes = kept.map(|held| (held.name.local.to_string(), held.value.to_string())).collect();
            Node::Element { name: local, attributes, children: Vec::new() }
        };
        self.hold(Some(Named(name)), node)
    }

    fn create_comment(&self, _: StrTendril) -> usize {
        self.hold(None, Node::Nothing)
    }

    fn create_pi(&self, _: StrTendril, _: StrTendril) -> usize {
        self.hold(None, Node::Nothing)
    }

    fn append(&self, parent: &usize, child: NodeOrText<usize>) {
        self.insert(*parent, None, child);
    }

    fn append_based_on_parent_node(&self, element: &usize, previous: &usize, child: NodeOrText<usize>) {
        if self.held.borrow()[*element].parent.is_some() {
            self.append_before_sibling(element, child);
        } else {
            self.append(previous, child);
        }
    }

    fn append_doctype_to_document(&self, _: StrTendril, _: StrTendril, _: StrTendril) {}

    fn get_template_contents(&self, target: &usize) -> usize {
        *target
    }

    fn same_node(&self, x: &usize, y: &usize) -> bool {
        x == y
    }

    fn set_quirks_mode(&self, _: QuirksMode) {}

    fn append_before_sibling(&self, sibling: &usize, new: NodeOrText<usize>) {
        let parent = self.held.borrow()[*sibling].parent;
        if let Some(parent) = parent {
            self.insert(parent, Some(*sibling), new);
        }
    }

    fn add_attrs_if_missing(&self, _: &usize, _: Vec<Attribute>) {}

    fn remove_from_parent(&self, target: &usize) {
        self.detach(*target);
    }

    fn reparent_children(&self, node: &usize, parent: &usize) {
        let mut held = self.held.borrow_mut();
        let Node::Element { children, .. } = &mut held[*node].node else { return };
        let moved = std::mem::take(children);
        moved.iter().for_each(|child| held[*child].parent = Some(*parent));
        if let Node::Element { children, .. } = &mut held[*parent].node {
            children.extend(moved);
        }
    }
}

pub(super) fn read(text: &str) -> Result<Tree, Large> {
    if text.matches('<').count() > TAGS * 2 {
        return Err(Large);
    }
    parse_document(Sink::new(), ParseOpts::default()).one(text)
}
