# The Cargo release profile strips the binary before RPM sees it.
%global debug_package %{nil}

Name:           easypp
Version:        0.1.0
Release:        1%{?dist}
Summary:        Build small C and C++ projects from their folder layout
License:        MIT
URL:            https://github.com/tcanabrava/easypp
Source0:        %{name}-%{version}.tar.gz

BuildRequires:  cargo
BuildRequires:  rust >= 1.95
BuildRequires:  gcc
Requires:       gcc-c++
Requires:       pkgconfig

%description
Build, run and test small C and C++ projects without writing a build file.

%prep
%autosetup

%build
cargo build --locked --release --bin easypp --target-dir target

%install
install -Dm755 target/release/easypp %{buildroot}%{_bindir}/easypp
install -d %{buildroot}%{_datadir}/bash-completion/completions \
           %{buildroot}%{_datadir}/fish/vendor_completions.d \
           %{buildroot}%{_datadir}/zsh/site-functions
target/release/easypp completions bash > %{buildroot}%{_datadir}/bash-completion/completions/easypp
target/release/easypp completions fish > %{buildroot}%{_datadir}/fish/vendor_completions.d/easypp.fish
target/release/easypp completions zsh > %{buildroot}%{_datadir}/zsh/site-functions/_easypp

%check
test "$(target/release/easypp --version)" = "easypp %{version}"

%files
%license LICENSE
%{_bindir}/easypp
%{_datadir}/bash-completion/completions/easypp
%{_datadir}/fish/vendor_completions.d/easypp.fish
%{_datadir}/zsh/site-functions/_easypp
