//! Telnet option negotiation (RFC 854, 857, 858, 1073, 1091), independent of any socket.

const IAC: u8 = 255;
const DONT: u8 = 254;
const DO: u8 = 253;
const WONT: u8 = 252;
const WILL: u8 = 251;
const SB: u8 = 250;
const SE: u8 = 240;

const OPT_BINARY: u8 = 0;
const OPT_ECHO: u8 = 1;
const OPT_SGA: u8 = 3;
const OPT_TTYPE: u8 = 24;
const OPT_NAWS: u8 = 31;

const TERMINAL: &[u8] = b"xterm-256color";
const MAX_SUBNEGOTIATION: usize = 1024;

#[derive(Clone, Copy)]
enum State {
    Data,
    Iac,
    Negotiate(u8),
    Sub,
    SubIac,
}

pub struct Telnet {
    state: State,
    sub: Vec<u8>,
    /// Options on our side and on the server's. Replying only to changes prevents loops.
    local: [bool; 256],
    remote: [bool; 256],
    size: (u16, u16),
    last_was_cr: bool,
}

impl Telnet {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self {
            state: State::Data,
            sub: Vec::new(),
            local: [false; 256],
            remote: [false; 256],
            size: (cols, rows),
            last_was_cr: false,
        }
    }

    /// Splits received bytes into (terminal output, replies to send).
    pub fn receive(&mut self, input: &[u8]) -> (Vec<u8>, Vec<u8>) {
        let mut out = Vec::with_capacity(input.len());
        let mut reply = Vec::new();
        for &b in input {
            match self.state {
                State::Data if b == IAC => self.state = State::Iac,
                State::Data => {
                    // Outside binary mode a bare CR is sent as CR NUL.
                    if !(b == 0 && self.last_was_cr && !self.remote[OPT_BINARY as usize]) {
                        out.push(b);
                    }
                    self.last_was_cr = b == b'\r';
                }
                State::Iac => {
                    self.state = match b {
                        WILL | WONT | DO | DONT => State::Negotiate(b),
                        SB => {
                            self.sub.clear();
                            State::Sub
                        }
                        IAC => {
                            out.push(IAC);
                            self.last_was_cr = false;
                            State::Data
                        }
                        _ => State::Data,
                    }
                }
                State::Negotiate(verb) => {
                    self.negotiate(verb, b, &mut reply);
                    self.state = State::Data;
                }
                State::Sub if b == IAC => self.state = State::SubIac,
                State::Sub => self.push_sub(b),
                State::SubIac if b == SE => {
                    if self.sub == [OPT_TTYPE, 1] && self.local[OPT_TTYPE as usize] {
                        reply.extend([IAC, SB, OPT_TTYPE, 0]);
                        reply.extend(TERMINAL);
                        reply.extend([IAC, SE]);
                    }
                    self.state = State::Data;
                }
                State::SubIac => {
                    self.push_sub(b);
                    self.state = State::Sub;
                }
            }
        }
        (out, reply)
    }

    fn push_sub(&mut self, b: u8) {
        if self.sub.len() < MAX_SUBNEGOTIATION {
            self.sub.push(b);
        }
    }

    fn negotiate(&mut self, verb: u8, opt: u8, reply: &mut Vec<u8>) {
        let i = opt as usize;
        match verb {
            WILL if !self.remote[i] => {
                let accept = matches!(opt, OPT_BINARY | OPT_ECHO | OPT_SGA);
                self.remote[i] = accept;
                reply.extend([IAC, if accept { DO } else { DONT }, opt]);
            }
            WONT if self.remote[i] => {
                self.remote[i] = false;
                reply.extend([IAC, DONT, opt]);
            }
            DO if !self.local[i] => {
                let accept = matches!(opt, OPT_BINARY | OPT_SGA | OPT_TTYPE | OPT_NAWS);
                self.local[i] = accept;
                reply.extend([IAC, if accept { WILL } else { WONT }, opt]);
                if opt == OPT_NAWS {
                    reply.extend(self.window_size());
                }
            }
            DONT if self.local[i] => {
                self.local[i] = false;
                reply.extend([IAC, WONT, opt]);
            }
            _ => {}
        }
    }

    fn window_size(&self) -> Vec<u8> {
        let mut v = vec![IAC, SB, OPT_NAWS];
        for b in self
            .size
            .0
            .to_be_bytes()
            .into_iter()
            .chain(self.size.1.to_be_bytes())
        {
            v.push(b);
            if b == IAC {
                v.push(IAC);
            }
        }
        v.extend([IAC, SE]);
        v
    }

    pub fn resize(&mut self, cols: u16, rows: u16) -> Vec<u8> {
        self.size = (cols, rows);
        if self.local[OPT_NAWS as usize] {
            self.window_size()
        } else {
            Vec::new()
        }
    }

    /// True when the server isn't echoing, so typed text must be shown locally.
    pub fn local_echo(&self) -> bool {
        !self.remote[OPT_ECHO as usize]
    }

    pub fn encode(&self, input: &[u8]) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() + 2);
        for (i, &b) in input.iter().enumerate() {
            out.push(b);
            if b == IAC {
                out.push(IAC);
            } else if b == b'\r'
                && !self.local[OPT_BINARY as usize]
                && input.get(i + 1) != Some(&b'\n')
            {
                out.push(if self.local_echo() { b'\n' } else { 0 });
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiates_split_across_reads_without_looping() {
        let mut t = Telnet::new(80, 24);
        assert_eq!(t.receive(&[b'a', IAC]), (vec![b'a'], vec![]));
        assert_eq!(
            t.receive(&[WILL, OPT_ECHO, b'b']),
            (vec![b'b'], vec![IAC, DO, OPT_ECHO])
        );
        assert!(!t.local_echo());
        assert!(t.receive(&[IAC, WILL, OPT_ECHO]).1.is_empty());
    }

    #[test]
    fn reports_window_size_and_terminal_type() {
        let mut t = Telnet::new(255, 24);
        let (_, r) = t.receive(&[IAC, DO, OPT_NAWS]);
        assert_eq!(
            r,
            [IAC, WILL, OPT_NAWS, IAC, SB, OPT_NAWS, 0, 255, 255, 0, 24, IAC, SE]
        );
        t.receive(&[IAC, DO, OPT_TTYPE]);
        let (_, r) = t.receive(&[IAC, SB, OPT_TTYPE, 1, IAC, SE]);
        assert!(r.windows(TERMINAL.len()).any(|w| w == TERMINAL));
    }

    #[test]
    fn refuses_unknown_options_and_unescapes_iac() {
        let mut t = Telnet::new(80, 24);
        assert_eq!(t.receive(&[IAC, DO, 99]).1, vec![IAC, WONT, 99]);
        assert_eq!(t.receive(&[IAC, IAC]).0, vec![255]);
        assert_eq!(t.encode(&[255]), vec![255, 255]);
        assert_eq!(t.encode(b"\r"), b"\r\n");
    }
}
