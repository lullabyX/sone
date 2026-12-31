use rmcp::ErrorData;
use rmcp::schemars::JsonSchema;
use serde::Deserialize;

use crate::local::is_local_id;
use crate::tidal_api::TidalClient;
use crate::SoneError;

#[derive(Deserialize, JsonSchema, Default)]
pub(super) struct NoArgs {}

pub(super) fn require_user_id(client: &TidalClient) -> Result<u64, ErrorData> {
    client
        .tokens
        .as_ref()
        .and_then(|t| t.user_id)
        .ok_or_else(|| ErrorData::internal_error("SONE is not signed in to Tidal", None))
}

/// The first line of every tool that needs TIDAL to know the track or album.
pub(crate) fn require_tidal(ids: &[u64]) -> Result<(), ErrorData> {
    if ids.iter().copied().any(is_local_id) {
        return Err(ErrorData::invalid_params(
            SoneError::LocalTrack.to_string(),
            None,
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::local::LOCAL_ID_BASE;
    use rmcp::model::ErrorCode;

    #[test]
    fn one_local_id_refuses_the_whole_call() {
        assert!(require_tidal(&[]).is_ok());
        assert!(require_tidal(&[1, 2]).is_ok());
        let refused = require_tidal(&[1, LOCAL_ID_BASE, 2]).unwrap_err();
        assert_eq!(refused.code, ErrorCode::INVALID_PARAMS);
        assert_eq!(refused.message, SoneError::LocalTrack.to_string());
    }
}
