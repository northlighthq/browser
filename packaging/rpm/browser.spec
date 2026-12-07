# Packages the staged tree (packaging/stage.sh) as it is; packaging/rpm/build.sh passes
# the values defined below with --define.
#   pkg_name    the product's name (packaging/name.env)
#   pkg_version stage.sh's RPM_VERSION
#   pkg_tree    the staged tree's root
#   pkg_files   the tree's paths, one per line, for the files section
#   pkg_summary, pkg_homepage, pkg_displayname, pkg_replaces  from packaging/name.env

# The tree holds release builds and libcef as they are tested: rpmbuild must not strip
# them, split debug information or add build-id links.
%global debug_package %{nil}
%global __os_install_post %{nil}
%define _build_id_links none
# The libraries in /opt/%%{pkg_name} are private: nothing else may resolve a dependency
# to them (the bundled libvulkan.so.1 in particular), and the executables' needs for
# them are met inside the package.
%global __provides_exclude_from ^/opt/%{pkg_name}/.*$
%global __requires_exclude ^(libcef\\.so|libvulkan\\.so\\.1|libvk_swiftshader\\.so)
# The same commit gives the same package.
%define use_source_date_epoch_as_buildtime 1
%define clamp_mtime_to_source_date_epoch 1

Name:           %{pkg_name}
Version:        %{pkg_version}
Release:        1
Summary:        %{pkg_summary}
# The browser; the plugin hosts (MIT OR Apache-2.0); CEF and Chromium (BSD-3-Clause and
# the licenses listed in /opt/%%{pkg_name}/CREDITS.html).
License:        GPL-3.0-or-later AND (MIT OR Apache-2.0) AND BSD-3-Clause
URL:            %{pkg_homepage}
ExclusiveArch:  x86_64
# The package under the browser's earlier working name: an upgrade replaces it.
Obsoletes:      %{pkg_replaces} < %{version}-%{release}
Provides:       %{pkg_replaces} = %{version}-%{release}
# Loaded with dlopen when present: security keys, PulseAudio/PipeWire audio, hardware
# OpenGL; and a font for pages that name none.
Recommends:     libfido2
Recommends:     pulseaudio-libs
Recommends:     libglvnd-egl
Recommends:     libglvnd-glx
Recommends:     liberation-sans-fonts

%description
%{pkg_displayname} is a Chromium-based web browser for Linux. Its goals are low
resident memory with many open tabs and resistance to automated infostealers.
This package is a development snapshot.

%install
# Modes as stage.sh fixed them; no ownership or extended attributes are carried over.
cp -R --preserve=mode,timestamps %{pkg_tree}/. %{buildroot}/

# No scriptlets: Fedora's file triggers refresh the desktop database, icon cache and
# AppStream data. The file list comes from the tree (build.sh); chrome-sandbox is in it
# with %%attr(4755,root,root).
%files -f %{pkg_files}
