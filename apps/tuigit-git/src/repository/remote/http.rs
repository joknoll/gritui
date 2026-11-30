use std::{io, path::Path, sync::Arc};

use grit_lib::{
    command_runner::{
        CommandRunner, CommandSpec, CommandStdio, RunningCommand, SystemCommandRunner,
    },
    config::{ConfigSet, environment::Environment},
    error::Result,
    remote::{
        HttpClientFactory,
        credentials::{Credential, CredentialProvider, HelperCredentialProvider},
        http_client::{HttpClient, UreqHttpClient},
    },
};

pub(super) struct ReadOnlyHttp<'a>(pub(super) &'a Environment);

impl ReadOnlyHttp<'_> {
    pub(super) fn client(&self, config: &ConfigSet) -> Result<UreqHttpClient> {
        let helpers = HelperCredentialProvider::new(config.clone())
            .with_command_runner(Arc::new(QuietHelperRunner));
        Ok(UreqHttpClient::from_config(config, self.0)?
            .with_credential_provider(Box::new(ReadOnlyHelpers(helpers))))
    }
}

impl HttpClientFactory for ReadOnlyHttp<'_> {
    fn create(&self, config: &ConfigSet) -> Result<Box<dyn HttpClient>> {
        Ok(Box::new(self.client(config)?.with_fixed_fetch_route()))
    }

    fn create_for_preflight(&self, config: &ConfigSet) -> Result<Box<dyn HttpClient>> {
        self.create(config)
    }
}

// Read configured helpers on challenge, never askpass, store, or erase.
struct ReadOnlyHelpers(HelperCredentialProvider);

impl CredentialProvider for ReadOnlyHelpers {
    fn fill(&self, input: &Credential) -> Result<Credential> {
        self.0.fill(input)
    }

    fn approve(&self, _credential: &Credential) -> Result<()> {
        Ok(())
    }

    fn reject(&self, _credential: &Credential) -> Result<()> {
        Ok(())
    }
}

struct QuietHelperRunner;

impl CommandRunner for QuietHelperRunner {
    fn spawn(&self, spec: &CommandSpec) -> io::Result<RunningCommand> {
        // TODO(grit): Drop this when helper lookup can opt out of probing the Git CLI.
        // Explicit and standard credential helper paths remain available.
        if spec.program == Path::new("git") && spec.args == ["--exec-path"] {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "gritui does not probe the Git executable for credential helper paths",
            ));
        }
        let mut spec = spec.clone().with_stderr(CommandStdio::Null);
        spec.env
            .set
            .push(("GIT_TERMINAL_PROMPT".into(), "0".into()));
        spec.env
            .set
            .push(("GCM_INTERACTIVE".into(), "never".into()));
        spec.env.remove.push("GIT_ASKPASS".into());
        spec.env.remove.push("SSH_ASKPASS".into());
        SystemCommandRunner.spawn(&spec)
    }
}
