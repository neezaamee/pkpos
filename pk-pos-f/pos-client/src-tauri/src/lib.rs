pub mod catalog;
pub mod db;
pub mod fbr;
pub mod printer;
pub mod worker;

use std::sync::atomic::AtomicU64;
use std::sync::{Arc, Mutex, RwLock};
use tauri::{Manager, State};

pub struct AppState {
    pub db: Arc<Mutex<rusqlite::Connection>>,
    pub fbr_client: Arc<RwLock<fbr::FbrClient>>,
    pub printer: Arc<RwLock<printer::ReceiptPrinter>>,
    pub counter: AtomicU64,
}

fn build_fbr_client_from_db(conn: &rusqlite::Connection) -> fbr::FbrClient {
    let s = db::get_all_settings(conn).unwrap_or_default();
    let token = db::get_setting(conn, "fbr_bearer_token")
        .ok()
        .flatten()
        .filter(|t| !t.trim().is_empty())
        .or_else(|| std::env::var("FBR_BEARER_TOKEN").ok())
        .unwrap_or_default();
    let pos_id = if !s.fbr_pos_id.trim().is_empty() {
        s.fbr_pos_id
    } else {
        std::env::var("FBR_POS_ID").unwrap_or_else(|_| "POS-001".to_string())
    };
    let ntn = if !s.fbr_ntn.trim().is_empty() {
        s.fbr_ntn
    } else {
        std::env::var("FBR_NTN").unwrap_or_else(|_| "1234567-8".to_string())
    };
    let base_url = std::env::var("FBR_BASE_URL")
        .unwrap_or_else(|_| "https://fbr-iris-sandbox.gov.pk".to_string());

    fbr::FbrClient::new(token, pos_id, base_url).with_ntn(ntn)
}

fn build_printer_from_db(conn: &rusqlite::Connection) -> printer::ReceiptPrinter {
    let s = db::get_all_settings(conn).unwrap_or_default();
    let connection = match s.printer_type.as_str() {
        "network" | "tcp" if !s.printer_ip.trim().is_empty() => printer::PrinterConnection::Network {
            host: s.printer_ip,
            port: s.printer_port,
        },
        "usb" => printer::PrinterConnection::Usb {
            vendor_id: 0,
            product_id: 0,
        },
        _ => printer::PrinterConnection::Mock,
    };
    printer::ReceiptPrinter::new(connection)
}

fn reload_runtime_clients(state: &AppState) {
    if let Ok(conn) = state.db.lock() {
        let new_fbr = build_fbr_client_from_db(&conn);
        let new_printer = build_printer_from_db(&conn);
        if let Ok(mut guard) = state.fbr_client.write() {
            *guard = new_fbr;
        }
        if let Ok(mut guard) = state.printer.write() {
            *guard = new_printer;
        }
    }
}

#[tauri::command]
async fn open_cash_drawer(state: State<'_, AppState>) -> Result<(), String> {
    let printer = state.printer.read().map_err(|e| e.to_string())?.clone();
    tokio::task::spawn_blocking(move || printer.open_drawer().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[tauri::command]
fn get_pending_outbox_count(state: State<'_, AppState>) -> Result<i64, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::get_pending_outbox_count(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
async fn sync_outbox_now(state: State<'_, AppState>) -> Result<worker::OutboxSyncResult, String> {
    let base_url = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let s = db::get_all_settings(&conn).unwrap_or_default();
        if !s.api_base_url.trim().is_empty() {
            s.api_base_url
        } else {
            "https://01pos.01output.com/api/v1".to_string()
        }
    };
    Ok(worker::flush_outbox_now(Arc::clone(&state.db), base_url).await)
}

#[tauri::command]
fn reset_outbox_now(state: State<'_, AppState>) -> Result<usize, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::reset_all_outbox_for_sync(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn enqueue_sale(state: State<'_, AppState>, sale_json: String) -> Result<String, String> {
    let mut conn = state.db.lock().map_err(|e| e.to_string())?;
    db::enqueue_sale_tx(&mut conn, &sale_json).map_err(|e| e.to_string())
}

#[tauri::command]
async fn process_sale(
    state: State<'_, AppState>,
    sale_json: String,
) -> Result<fbr::ProcessResult, String> {
    let counter_val = state
        .counter
        .fetch_add(1, std::sync::atomic::Ordering::SeqCst);

    let parsed_id = serde_json::from_str::<serde_json::Value>(&sale_json)
        .ok()
        .and_then(|v| {
            v.get("id")
                .and_then(|s| s.as_str())
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
        });

    let fbr_client_snapshot = state.fbr_client.read().map_err(|e| e.to_string())?.clone();
    let result = fbr::process_sale_impl(&state.db, &fbr_client_snapshot, counter_val, &sale_json).await?;

    // Attempt to print receipt automatically on blocking pool without failing the sale if printing errors
    let db_arc = Arc::clone(&state.db);
    let print_fbr_res: Option<printer::FbrResult> = (&result).into();

    if let (Some(fbr_res), Some(ref id)) = (print_fbr_res, parsed_id) {
        let print_payload = if let Ok(conn) = db_arc.lock() {
            if let Ok(sale_with_items) = db::get_local_sale_with_items(&conn, id) {
                let s = db::get_all_settings(&conn).unwrap_or_default();
                let seller = printer::SellerInfo {
                    name: s.seller_name,
                    ntn: s.fbr_ntn,
                    strn: s.fbr_strn,
                    address: s.seller_address,
                    province: s.seller_province,
                };
                Some((sale_with_items, seller))
            } else {
                None
            }
        } else {
            None
        };

        if let Some((sale_with_items, seller)) = print_payload {
            let printer_opt = state.printer.read().ok().map(|g| g.clone());
            if let Some(printer_clone) = printer_opt {
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = printer_clone.print_detailed_sale(
                        &sale_with_items.sale,
                        &sale_with_items.items,
                        &fbr_res,
                        &seller,
                    );
                })
                .await;
            }
        }
    }

    Ok(result)
}

#[tauri::command]
async fn sync_catalog(state: State<'_, AppState>) -> Result<catalog::CatalogSyncSummary, String> {
    let summary = catalog::sync_catalog_from_api(&state.db, None).await?;
    reload_runtime_clients(&state);
    Ok(summary)
}

#[tauri::command]
fn get_cached_products(
    state: State<'_, AppState>,
    query: Option<String>,
) -> Result<Vec<db::CachedProduct>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::get_cached_products(&conn, query.as_deref()).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_product_by_barcode(
    state: State<'_, AppState>,
    barcode: String,
) -> Result<Option<db::CachedProduct>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::get_product_by_barcode(&conn, &barcode).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_local_sales(
    state: State<'_, AppState>,
    limit: Option<usize>,
) -> Result<Vec<db::LocalSaleSummary>, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::get_local_sales_summary(&conn, limit.unwrap_or(50)).map_err(|e| e.to_string())
}

#[tauri::command]
fn get_local_sale_details(
    state: State<'_, AppState>,
    sale_id: String,
) -> Result<db::LocalSaleWithItems, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::get_local_sale_with_items(&conn, &sale_id).map_err(|e| e.to_string())
}

#[tauri::command]
async fn reprint_receipt(state: State<'_, AppState>, sale_id: String) -> Result<(), String> {
    let (sale_with_items, seller, fbr_res) = {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        let sale_with_items = db::get_local_sale_with_items(&conn, &sale_id).map_err(|e| e.to_string())?;
        let s = db::get_all_settings(&conn).unwrap_or_default();
        let seller = printer::SellerInfo {
            name: s.seller_name,
            ntn: s.fbr_ntn,
            strn: s.fbr_strn,
            address: s.seller_address,
            province: s.seller_province,
        };

        let fbr_res = if let Some(ref usin) = sale_with_items.sale.fbr_usin {
            printer::FbrResult::Submitted { usin: usin.clone() }
        } else {
            let provisional_ref = sale_with_items
                .sale
                .provisional_ref
                .clone()
                .unwrap_or_else(|| format!("PROV-{}-{}", s.fbr_pos_id, sale_with_items.sale.sale_number));
            printer::FbrResult::Offline { provisional_ref }
        };

        (sale_with_items, seller, fbr_res)
    };

    let printer = state.printer.read().map_err(|e| e.to_string())?.clone();
    tokio::task::spawn_blocking(move || {
        printer
            .print_detailed_sale(&sale_with_items.sale, &sale_with_items.items, &fbr_res, &seller)
            .map_err(|e| e.to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn clear_cached_products(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::clear_product_cache(&conn).map_err(|e| e.to_string())?;
    let _ = db::set_setting(&conn, "server_updated_at", "");
    Ok(())
}

#[tauri::command]
fn clear_local_sales(state: State<'_, AppState>) -> Result<(), String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::clear_local_sales(&conn).map_err(|e| e.to_string())?;
    Ok(())
}

#[tauri::command]
fn get_settings(state: State<'_, AppState>) -> Result<db::PosSettings, String> {
    let conn = state.db.lock().map_err(|e| e.to_string())?;
    db::get_all_settings(&conn).map_err(|e| e.to_string())
}

#[tauri::command]
fn save_settings(state: State<'_, AppState>, settings: db::PosSettings) -> Result<(), String> {
    {
        let conn = state.db.lock().map_err(|e| e.to_string())?;
        db::save_all_settings(&conn, &settings).map_err(|e| e.to_string())?;
    }
    reload_runtime_clients(&state);
    Ok(())
}

#[tauri::command]
async fn test_printer(state: State<'_, AppState>) -> Result<(), String> {
    let printer = state.printer.read().map_err(|e| e.to_string())?.clone();
    tokio::task::spawn_blocking(move || printer.test_print().map_err(|e| e.to_string()))
        .await
        .map_err(|e| e.to_string())?
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let app_data_dir = app
                .path()
                .app_data_dir()
                .unwrap_or_else(|_| std::path::PathBuf::from("."));
            let _ = std::fs::create_dir_all(&app_data_dir);
            let db_path = app_data_dir.join("pos_client.db");

            let conn = rusqlite::Connection::open(&db_path)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;

            // 1. Run SQLite migrations
            db::run_migrations(&conn)
                .map_err(|e| Box::new(e) as Box<dyn std::error::Error>)?;

            // 2. Crash recovery: reset in-flight processing records to pending
            let _ = db::recover_in_flight_records(&conn);

            let db_arc = Arc::new(Mutex::new(conn));

            // 3. Launch background outbox worker
            let worker_db = Arc::clone(&db_arc);
            let base_url = std::env::var("POS_API_BASE_URL")
                .unwrap_or_else(|_| "https://01pos.01output.com/api/v1".to_string());

            tauri::async_runtime::spawn(async move {
                worker::start_outbox_worker(worker_db, base_url).await;
            });

            // 4. Initialize FBR client & printer from SQLite settings (falling back to env)
            let (fbr_client, printer) = {
                let conn = db_arc.lock().map_err(|e| e.to_string())?;
                (build_fbr_client_from_db(&conn), build_printer_from_db(&conn))
            };

            app.manage(AppState {
                db: db_arc,
                fbr_client: Arc::new(RwLock::new(fbr_client)),
                printer: Arc::new(RwLock::new(printer)),
                counter: AtomicU64::new(1),
            });

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            get_pending_outbox_count,
            sync_outbox_now,
            reset_outbox_now,
            enqueue_sale,
            process_sale,
            open_cash_drawer,
            sync_catalog,
            get_cached_products,
            get_product_by_barcode,
            get_local_sales,
            get_local_sale_details,
            reprint_receipt,
            get_settings,
            save_settings,
            test_printer,
            clear_cached_products,
            clear_local_sales
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
