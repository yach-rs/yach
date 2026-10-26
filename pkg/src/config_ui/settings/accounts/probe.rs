use crate::application_runtime::MessagingCredentialsError;
use tyto::{ConnectionTransport, MessagingError};

/// Pre-save probe presentation; success is not a durable health assertion.
#[derive(Debug)]
pub(super) enum ProbeState {
    Passed,
    TypedFailure(MessagingError),
    OperationFailure(MessagingCredentialsError),
    Superseded,
}

/// Translates the credential owner's safe probe boundary without parsing diagnostic prose.
pub(super) fn check_probe(result: Result<bool, MessagingCredentialsError>) -> ProbeState {
    match result {
        Ok(true) => ProbeState::Passed,
        Ok(false) => ProbeState::Superseded,
        Err(MessagingCredentialsError::TestFailed(error @ MessagingError::ChannelConnectionFailed { .. })) => {
            ProbeState::TypedFailure(error)
        }
        Err(MessagingCredentialsError::TestFailed(error)) => ProbeState::TypedFailure(error),
        Err(error) => ProbeState::OperationFailure(error),
    }
}

/// Maps existing-credential verification while retaining genuinely typed Tyto failures.
pub(super) fn check_existing_probe(result: Result<bool, MessagingError>) -> ProbeState {
    match result {
        Ok(true) => ProbeState::Passed,
        Ok(false) => ProbeState::Superseded,
        Err(error @ MessagingError::ChannelConnectionFailed { .. }) => ProbeState::TypedFailure(error),
        Err(error) => ProbeState::TypedFailure(error),
    }
}

/// Constructs a capability-specific proposal from its caller-provided transport.
pub(super) fn proposed_transport(
    transport: ConnectionTransport,
    capability: Capability,
) -> Result<ConnectionTransport, ProposalError> {
    match (transport, capability) {
        (ConnectionTransport::Email(mut config), Capability::EmailReading) => {
            config.smtp_server = None;
            config.smtp_port = None;
            Ok(ConnectionTransport::Email(config))
        }
        (ConnectionTransport::Email(mut config), Capability::EmailSending) => {
            config.imap_server = None;
            config.imap_port = None;
            Ok(ConnectionTransport::Email(config))
        }
        (transport @ (ConnectionTransport::Slack(_) | ConnectionTransport::Telegram(_)), Capability::Chat) => {
            Ok(transport)
        }
        _ => Err(ProposalError::CapabilityMismatch),
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum ProposalError {
    CapabilityMismatch,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Capability {
    EmailReading,
    EmailSending,
    Chat,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application_runtime::MessagingCredentialsError;
    use keyring::Error as KeyringError;

    #[test]
    fn proposed_email_transport_removes_only_opposite_direction_fields() {
        let original = ConnectionTransport::Email(tyto::EmailConfig {
            imap_server: Some("imap.example".into()),
            imap_port: Some(993),
            smtp_server: Some("smtp.example".into()),
            smtp_port: Some(587),
            ..Default::default()
        });

        let ConnectionTransport::Email(reading) =
            proposed_transport(original.clone(), Capability::EmailReading).unwrap()
        else {
            panic!()
        };
        assert_eq!(reading.imap_server.as_deref(), Some("imap.example"));
        assert_eq!(reading.imap_port, Some(993));
        assert_eq!(reading.smtp_server, None);
        assert_eq!(reading.smtp_port, None);

        let ConnectionTransport::Email(sending) = proposed_transport(original, Capability::EmailSending).unwrap()
        else {
            panic!()
        };
        assert_eq!(sending.smtp_server.as_deref(), Some("smtp.example"));
        assert_eq!(sending.smtp_port, Some(587));
        assert_eq!(sending.imap_server, None);
        assert_eq!(sending.imap_port, None);
    }

    #[test]
    fn proposed_chat_transport_is_preserved_and_mismatches_are_rejected() {
        let chat = ConnectionTransport::Slack(tyto::SlackConfig {
            auto_thread_reply: Some(true),
            thread_ttl_hours: Some(24),
            unfurl_links: Some(false),
            ..Default::default()
        });
        let ConnectionTransport::Slack(preserved) = proposed_transport(chat, Capability::Chat).unwrap() else {
            panic!()
        };
        assert_eq!(preserved.auto_thread_reply, Some(true));
        assert_eq!(preserved.thread_ttl_hours, Some(24));
        assert_eq!(preserved.unfurl_links, Some(false));
        assert!(matches!(
            proposed_transport(ConnectionTransport::Slack(preserved), Capability::EmailReading),
            Err(ProposalError::CapabilityMismatch)
        ));
    }

    #[test]
    fn probe_results_preserve_typed_errors_and_distinguish_superseded() {
        let typed_error = MessagingError::ChannelConnectionFailed {
            listener_type: tyto::ListenerType::Email,
            message: "imap connection failed".into(),
        };
        assert!(matches!(
            check_existing_probe(Err(typed_error)),
            ProbeState::TypedFailure(MessagingError::ChannelConnectionFailed {
                listener_type: tyto::ListenerType::Email,
                message,
            }) if message == "imap connection failed"
        ));
        assert!(matches!(
            check_probe(Err(MessagingCredentialsError::Storage(KeyringError::NoEntry))),
            ProbeState::OperationFailure(MessagingCredentialsError::Storage(KeyringError::NoEntry))
        ));
        assert!(matches!(check_probe(Ok(false)), ProbeState::Superseded));
        assert!(matches!(check_probe(Ok(true)), ProbeState::Passed));
    }
}
