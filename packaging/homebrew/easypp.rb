class Easypp < Formula
  desc "Build small C and C++ projects from their folder layout"
  homepage "https://github.com/tcanabrava/easypp"
  url "https://github.com/tcanabrava/easypp.git", revision: "515c6a5f6d85fbf7d1c4b4a7c653d92030582803"
  version "0.1.0"
  license "MIT"
  head "https://github.com/tcanabrava/easypp.git", branch: "main"

  depends_on "rust" => :build
  depends_on "pkgconf"

  def install
    system "cargo", "install", *std_cargo_args
    generate_completions_from_executable(bin/"easypp", "completions")
  end

  test do
    system bin/"easypp", "new", "hello"
    assert_path_exists testpath/"hello/src/bin/hello.cpp"
  end
end
