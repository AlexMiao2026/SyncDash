use crate::project::cargo_environment;
use builder_core::{BuildError, BuildResult, BuildTier as Tier, Host, Runtime};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Package {
    LegacyInstaller,
    Installer(Tier),
    AppSelf(Tier),
}

impl Package {
    pub(crate) fn parse(command: &[String], host: Host) -> BuildResult<Option<Self>> {
        let package = match command {
            [action, target, args @ ..] if action == "build" && target == "installer" => match args
            {
                [] => Self::LegacyInstaller,
                [tier] => Self::Installer(Tier::parse(tier)?),
                _ => return Err(BuildError::new("build installer accepts at most one tier")),
            },
            [action, args @ ..] if action == "app-self" => {
                if host != Host::Macos {
                    return Err(BuildError::new("app-self is available only on macOS"));
                }
                Self::AppSelf(match args {
                    [] => Tier::Max,
                    [tier] => Tier::parse(tier)?,
                    _ => return Err(BuildError::new("app-self accepts at most one tier")),
                })
            }
            _ => return Ok(None),
        };
        Ok(Some(package))
    }

    pub(crate) fn tier(self) -> Tier {
        match self {
            Self::LegacyInstaller => Tier::Release,
            Self::Installer(tier) | Self::AppSelf(tier) => tier,
        }
    }

    pub(crate) fn phase(self, bundles: &str) -> String {
        let kind = match self {
            Self::AppSelf(_) => "SELF-USE APP",
            _ => "INSTALLER",
        };
        format!(
            "{kind} - SyncDash {} - tauri build ({bundles})",
            self.tier().output_label()
        )
    }

    pub(crate) fn environment(self, runtime: &Runtime) -> Vec<(String, Option<String>)> {
        cargo_environment(runtime, &self.tier().release_environment(runtime.host()))
    }

    pub(crate) fn build(self, runtime: &Runtime, bundles: &str) -> BuildResult<()> {
        runtime.phase(&self.phase(bundles), || {
            runtime.run(
                "npx",
                ["tauri", "build", "--bundles", bundles, "--", "--locked"],
                &runtime.path("Dev"),
                &self.environment(runtime),
            )
        })?;
        Ok(())
    }
}
