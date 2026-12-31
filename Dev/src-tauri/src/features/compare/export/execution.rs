//! Issue reveal authority before writing and revoke it on every failure, including worker panic.
//! Otherwise a stale receipt could reveal the previous file. Publish by rename to preserve it on interruption.

use std::io::BufWriter;
use std::path::PathBuf;
use std::sync::Arc;

use crate::contracts::compare::{CompareIdentity, CsvExportDto, CsvRowPresentationDto, PlanDto};
use crate::features::compare::evidence::repository::CompareResultRepository;
use crate::features::compare::export::filename::default_export_filename;
use crate::features::compare::export::receipt::CsvExportReceiptRepository;
use crate::features::compare::export::render::write_compare_csv;

/// Share the exact plan while the Save dialog is open without pinning the Identical rows.
pub(crate) struct ExportSource {
    pub(crate) default_filename: String,
    plan: PlanDto,
}

pub(crate) fn prepare(
    results: &CompareResultRepository,
    compare_identity: &CompareIdentity,
) -> Result<ExportSource, String> {
    let retained = results
        .require_exact(compare_identity)
        .map_err(|error| error.to_string())?;
    let default_filename = default_export_filename(
        &retained.owner().job_name,
        retained.identity().compare_run_id,
        syncdash::foundation::time::now_ms(),
    )?;
    Ok(ExportSource {
        default_filename,
        plan: retained.plan(),
    })
}

pub(crate) async fn write_to(
    receipts: Arc<CsvExportReceiptRepository>,
    source: ExportSource,
    destination: PathBuf,
    rows: Vec<CsvRowPresentationDto>,
) -> Result<CsvExportDto, String> {
    let receipt_id = receipts.issue(destination.clone())?;
    let write_result = tauri::async_runtime::spawn_blocking({
        let destination = destination.clone();
        move || {
            let mut staged = syncdash::fs::staged::Staged::create(&destination)
                .map_err(|error| format!("{}: {error}", destination.display()))?;
            let row_count = write_compare_csv(
                &mut BufWriter::new(&mut staged),
                &source.plan.header,
                &source.plan.ops,
                &source.plan.metas,
                &rows,
            )?;
            staged
                .seal(true)
                .and_then(|()| staged.commit())
                .map_err(|error| format!("{}: {error}", destination.display()))?;
            Ok::<usize, String>(row_count)
        }
    })
    .await;
    let row_count = match write_result {
        Ok(Ok(row_count)) => row_count,
        Ok(Err(error)) => {
            receipts.revoke(&receipt_id);
            return Err(error);
        }
        Err(error) => {
            receipts.revoke(&receipt_id);
            return Err(format!("The CSV export worker failed: {error}"));
        }
    };
    Ok(CsvExportDto::Exported {
        row_count,
        display_path: destination.to_string_lossy().into_owned(),
        receipt_id,
    })
}
