use fk_remote_protocol::HostMessage;

pub enum Outgoing {
    Binary(Vec<u8>),
    Text(HostMessage),
    Close,
}

pub trait Sink {
    fn send(&self, message: Outgoing);
}
