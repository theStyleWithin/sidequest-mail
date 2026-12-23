#!/usr/bin/env bash
# Starts a throwaway Dovecot on 127.0.0.1:14143 (STARTTLS) and :14993 (TLS) and runs the real-server
# test against it. Needs `dovecot-imapd` and `openssl` installed, and sudo (Dovecot drops privileges).
set -euo pipefail
cd "$(dirname "$0")/.."
D=$(mktemp -d /tmp/dvtest.XXXXXX)
UID_=$(id -u); GID_=$(id -g)
if [ "$UID_" = 0 ]; then UID_=1000; GID_=1000; fi   # Dovecot refuses to serve mail as root
mkdir -p "$D/mail/ada" "$D/run"
chown -R "$UID_:$GID_" "$D/mail"
chmod 755 "$D"
openssl req -x509 -newkey rsa:2048 -nodes -keyout "$D/key.pem" -out "$D/cert.pem" -days 2 -subj "/CN=localhost" 2>/dev/null
echo "ada:{PLAIN}secret:::::" > "$D/users"
cat > "$D/dovecot.conf" <<CONF
base_dir = $D/run
log_path = $D/log
protocols = imap
listen = 127.0.0.1
default_vsz_limit = 512M
mail_location = maildir:$D/mail/%u
first_valid_uid = $UID_
last_valid_uid = $UID_
disable_plaintext_auth = no
ssl = yes
ssl_cert = <$D/cert.pem
ssl_key = <$D/key.pem
auth_mechanisms = plain login
passdb {
 driver = passwd-file
 args = scheme=PLAIN username_format=%u $D/users
}
userdb {
 driver = passwd-file
 args = username_format=%u $D/users
 default_fields = uid=$UID_ gid=$GID_ home=$D/mail/%u
}
namespace inbox {
 inbox = yes
 mailbox Drafts {
  special_use = \\Drafts
  auto = create
 }
}
service imap-login {
 inet_listener imap {
  port = 14143
 }
 inet_listener imaps {
  port = 14993
 }
}
service auth {
 user = root
}
CONF
SUDO=""; [ "$(id -u)" != 0 ] && SUDO="sudo"
$SUDO dovecot -c "$D/dovecot.conf" >/dev/null 2>&1 </dev/null
cleanup() { $SUDO dovecot -c "$D/dovecot.conf" stop >/dev/null 2>&1 || true; }
trap cleanup EXIT
for _ in $(seq 1 30); do (echo > /dev/tcp/127.0.0.1/14143) 2>/dev/null && break; sleep 0.5; done
DOVECOT_MAILDIR="$D/mail/ada" cargo test -p garden_imap --test dovecot -- --nocapture
