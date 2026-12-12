use anyhow::{Result, bail, ensure};
use serde::Serialize;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Selection {
    #[default]
    Imported,
    NativeLan,
    TailscaleDirect,
    Derp,
    Rendezvous,
}

impl TryFrom<i32> for Selection {
    type Error = anyhow::Error;

    fn try_from(value: i32) -> Result<Self> {
        Ok(match value {
            0 => Self::Imported,
            1 => Self::NativeLan,
            2 => Self::TailscaleDirect,
            3 => Self::Derp,
            4 => Self::Rendezvous,
            _ => bail!("Unknown connection path"),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Provider {
    NativeLan,
    Rendezvous,
}

impl Provider {
    pub(crate) fn select(selection: Selection, profile: &str) -> Result<Self> {
        let internet_profile = profile.trim_start().starts_with('{');
        match selection {
            Selection::Imported if internet_profile => Ok(Self::Rendezvous),
            Selection::Imported => Ok(Self::NativeLan),
            Selection::NativeLan => {
                ensure!(
                    !internet_profile,
                    "Native LAN requires the host’s public certificate"
                );
                Ok(Self::NativeLan)
            }
            Selection::Rendezvous => {
                ensure!(
                    internet_profile,
                    "This path requires a ZDesk Internet profile"
                );
                Ok(Self::Rendezvous)
            }
            Selection::TailscaleDirect | Selection::Derp => {
                bail!("The selected Tailscale path is unavailable in this build")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_choice_never_falls_back_to_another_provider() {
        assert_eq!(
            Provider::select(Selection::NativeLan, "certificate").unwrap(),
            Provider::NativeLan
        );
        assert!(Provider::select(Selection::NativeLan, " {}").is_err());
        assert!(Provider::select(Selection::Rendezvous, "certificate").is_err());
        for choice in [Selection::TailscaleDirect, Selection::Derp] {
            assert!(Provider::select(choice, "certificate").is_err());
            assert!(Provider::select(choice, "{}").is_err());
        }
        assert!(Selection::try_from(-1).is_err());
    }

    #[test]
    fn previously_imported_descriptors_keep_their_provider() {
        assert_eq!(
            Provider::select(Selection::Imported, "certificate").unwrap(),
            Provider::NativeLan
        );
        assert_eq!(
            Provider::select(Selection::Imported, " {}").unwrap(),
            Provider::Rendezvous
        );
    }
}
