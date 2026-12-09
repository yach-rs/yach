#!/usr/bin/env bash
source "$(dirname -- "${BASH_SOURCE[0]}")/payload.sh"

rpmbuild -bb --nodeps --define "_topdir $stage/rpm" --define "yach_version $version" \
    --define "yach_payload $payload" "$packaging/yach.spec"
mv -- "$stage"/rpm/RPMS/x86_64/yach-*.rpm "$output.rpm"
rpm -qpl "$output.rpm"
