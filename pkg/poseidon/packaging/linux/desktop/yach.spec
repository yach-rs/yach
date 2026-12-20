%global debug_package %{nil}
%global _prefix /usr
Name: yach
Version: %{yach_version}
Release: 1%{?dist}
Summary: The loop orchestrator for those who craft code
License: LicenseRef-Unspecified
Requires: git
Requires: alsa-lib
Requires: vulkan-loader

%description
Guide people and coding agents through project work using your existing harnesses.

%install
mkdir -p "%{buildroot}"
cp -a "%{yach_payload}/usr" "%{buildroot}/"

%files
%{_bindir}/yach
%{_datadir}/applications/me.yach.desktop
%{_datadir}/icons/hicolor/scalable/apps/me.yach.svg
