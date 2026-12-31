//! One-use review challenge, approval, and issued-token vocabulary.

use super::apply::ApplyReview;

#[derive(Clone, Debug)]
pub(crate) enum ReviewChallenge {
    InteractiveApply { review: ApplyReview },
}

/// Approval names the challenge binding the token to the reviewed plan. It carries no choices.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ReviewApproval {
    InteractiveApply,
}

#[derive(Clone, Debug)]
pub(crate) struct IssuedChallenge {
    pub(crate) challenge_id: String,
    pub(crate) expires_at_ms: u64,
}

#[derive(Clone, Debug)]
pub(crate) struct IssuedAuthorization {
    pub(crate) authorization_token: String,
    pub(crate) expires_at_ms: u64,
}
