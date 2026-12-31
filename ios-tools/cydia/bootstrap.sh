#!/bin/bash
set -euo pipefail
export PATH=/usr/bin:/bin:/usr/sbin:/sbin
export HOME=/var/root
stage=/usr/libexec/brighton-cydia
exec >>/var/log/brighton-cydia.log 2>&1
trap 'result=$?; echo "cydia bootstrap failed: ${result}"; exit "${result}"' ERR
if [[ -f /var/lib/brighton/cydia-ready ]]; then
    exit 0
fi
# keep firmware.sh and apt support without installing the Cydia app
mkdir -p /etc/dpkg/dpkg.cfg.d
echo 'path-exclude=/Applications/Cydia.app/*' > /etc/dpkg/dpkg.cfg.d/brighton-melder
/usr/bin/dpkg --unpack "${stage}"/packages/*.deb
/usr/libexec/cydia/firmware.sh
MELDER=1 /usr/bin/dpkg --configure -a
test -x /Applications/Melder.app/Melder
test -u /usr/libexec/melder/melderhelper
test ! -e /Applications/Cydia.app/Cydia
/usr/libexec/brighton_ctl refresh
mkdir -p /var/lib/brighton
touch /var/lib/brighton/cydia-ready
# retain the log and dpkg database, release the bootstrap archives after success
rm -f "${stage}"/packages/*.deb
echo 'cydia bootstrap complete'
