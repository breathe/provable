//! Whether a service may be stopped: what is judged before it is.

/// That one service may be stopped, once. Only this module makes one, so whoever stops a
/// service has had it judged; and it is used up by the stop, so the next is judged again.
#[derive(Debug, PartialEq, Eq)]
pub struct MayStop {
    service: String,
}

impl MayStop {
    /// The service that may be stopped, and no other.
    pub fn service(&self) -> &str {
        &self.service
    }
}

/// Why a service may not be stopped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MayNotStop {
    /// Not now, and what was said of it: to be asked again later, nothing touched.
    NotNow(String),
    /// Whether it may could not be told, and why.
    Unknown(String),
}

/// What a service's own command answered when it was asked whether a stop would cut
/// something short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The service declares no such command: a stop never cuts anything short.
    NoneDeclared,
    /// The command ended with a status, and the end of what it said.
    Ended { program: String, status: i32, said: String },
    /// The command gave no status: why.
    None(String),
}

/// The status a command gives for "not now": `EX_TEMPFAIL`, as a deploy command's.
const NOT_NOW: i32 = 75;

/// Whether `service` may be stopped, from what its command answered while it ran.
pub fn judge_stop(service: &str, answer: Answer) -> Result<MayStop, MayNotStop> {
    match answer {
        Answer::NoneDeclared | Answer::Ended { status: 0, .. } => Ok(MayStop {
            service: service.to_owned(),
        }),
        Answer::Ended {
            status: NOT_NOW, said, ..
        } => Err(MayNotStop::NotNow(said)),
        Answer::Ended { program, status, said } => Err(MayNotStop::Unknown(format!(
            "{program} ended with exit status: {status}: {said}"
        ))),
        Answer::None(why) => Err(MayNotStop::Unknown(why)),
    }
}

/// Whether `service` may be stopped to put back the version before, from its health on the
/// one that replaced it. One that is not healthy may, without being asked what a stop would
/// cut short: it does not do its work, and its answer would be the broken version's.
pub fn judge_going_back(service: &str, health: Result<(), &str>) -> Result<MayStop, MayNotStop> {
    match health {
        Err(_) => Ok(MayStop {
            service: service.to_owned(),
        }),
        Ok(()) => Err(MayNotStop::NotNow("it is healthy on the version it runs".into())),
    }
}
