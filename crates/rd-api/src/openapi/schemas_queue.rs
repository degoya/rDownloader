//! Component schemas of the queue's package export (RD-1210-01) and re-resolve (RD-1210-01,
//! RD-1250-05), the Usenet server and category imports (RD-1590-02, RD-1590-04), apart from the shared ones in `schemas.rs` so neither file outgrows the 500-line
//! rule.

use utoipa::OpenApi;

use crate::dto;

/// The package export request and its formats; the re-resolve request and its answer.
#[derive(OpenApi)]
#[openapi(components(schemas(
    dto::PackageExportRequest,
    dto::PackageExportFormat,
    dto::ReresolveRequest,
    dto::ReresolveResponse,
    dto::ReresolveResult,
    rd_api_core::import_upload::ImportFileUpload,
    rd_api_core::foreign_config::ForeignFormat,
    rd_api_queue::usenet_import::UsenetImportPreview,
    rd_api_queue::usenet_import::UsenetImportCandidate,
    rd_api_queue::usenet_import::UsenetImportStatus,
    rd_api_queue::usenet_import::UsenetImportChoices,
    rd_api_queue::usenet_import::UsenetImportOutcome,
    rd_api_queue::usenet_import::UsenetImportRefusal,
    rd_api_admin::category_import::CategoryImportPreview,
    rd_api_admin::category_import::CategoryImportCandidate,
    rd_api_admin::category_import::CategoryImportExisting,
    rd_api_admin::category_import::CategoryImportStatus,
    rd_api_admin::category_import::CategoryImportAction,
    rd_api_admin::category_import::CategoryImportChoice,
    rd_api_admin::category_import::CategoryImportChoices,
    rd_api_admin::category_import::CategoryImportOutcome,
    rd_api_admin::category_import::CategoryImportRefusal,
    rd_api_admin::config_handlers::CategoryDefaultPriorityRequest,
    rd_api_admin::config_handlers::CategoryDefaultPriorityResponse,
)))]
pub(crate) struct QueueSchemas;
