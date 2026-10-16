//! The encryption every connection uses. Encrypted but the server's
//! certificate unchecked, as libpq's `sslmode=require` is: hosts like
//! Supabase sign theirs with their own authority, and macOS refuses
//! Supabase's certificates even with that authority trusted.

use native_tls::TlsConnector;
use postgres_native_tls::MakeTlsConnector;

pub fn tls_connector() -> Result<MakeTlsConnector, String> {
    let connector = TlsConnector::builder()
        .danger_accept_invalid_certs(true)
        .build()
        .map_err(|error| format!("postgres encryption: {error}"))?;
    Ok(MakeTlsConnector::new(connector))
}
