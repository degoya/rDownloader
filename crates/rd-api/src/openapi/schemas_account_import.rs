//! Component schemas of the account import (RD-1590-01), apart from the shared ones in
//! `schemas.rs` so neither file outgrows the 500-line rule.

use utoipa::OpenApi;

use rd_api_admin::account_import;

/// The preview's and the import's requests and answers.
#[derive(OpenApi)]
#[openapi(components(schemas(
    account_import::AccountImportPreviewRequest,
    account_import::AccountImportRequest,
    account_import::AccountImportPreview,
    account_import::AccountImportEntry,
    account_import::AccountImportStatus,
    account_import::AccountImportResponse,
    account_import::AccountImportResult,
    account_import::AccountImportOutcome,
)))]
pub(crate) struct AccountImportSchemas;
