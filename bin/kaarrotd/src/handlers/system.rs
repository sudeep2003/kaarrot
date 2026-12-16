use kaarrot_core::SystemCleanup;
use kaarrot_platform::ctx::Ctx;

pub async fn forget_system_changes(ctx: &Ctx) -> Result<SystemCleanup, String> {
    let hosts = kaarrot_vhost::hosts::remove_all_managed().await;
    let ca = kaarrot_tls::local_ca::untrust_root_ca(ctx).await;
    match (hosts, ca) {
        (Ok(hosts_entries_removed), Ok(ca_untrusted)) => Ok(SystemCleanup {
            hosts_entries_removed,
            ca_untrusted,
        }),
        (hosts, ca) => {
            let hosts = match hosts {
                Ok(n) => format!("{n} hosts entr{} removed", if n == 1 { "y" } else { "ies" }),
                Err(e) => format!("the hosts entries were not removed ({e:#})"),
            };
            let ca = match ca {
                Ok(true) => "the certificate authority is no longer trusted".to_owned(),
                Ok(false) => "the certificate authority was not trusted".to_owned(),
                Err(e) => format!("the certificate authority is still trusted ({e:#})"),
            };
            Err(format!("Not everything was cleaned up: {hosts}; {ca}."))
        }
    }
}
