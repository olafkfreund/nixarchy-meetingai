# nixpkgs' sherpa-onnx (1.13.8) raised to 2.0.1 so the C library matches the sherpa-onnx crate in Cargo.lock.
# Drop this when nixpkgs ships 2.0.x; the `sherpa-version-match` flake check fails on any drift.
{
  lib,
  sherpa-onnx,
  fetchFromGitHub,
  fetchurl,
}:
let
  version = "2.0.1";
  # The tarballs 2.0.1's CMake FetchContent asks for, pinned here rather than
  # inherited from nixpkgs, whose list follows the version nixpkgs ships (#185):
  # nixpkgs 1.13.8's list (the set 2.0.1 has built with), plus fbank 1.22.4 and utf8proc.
  cache = [
    {
      name = "espeak-ng-ed530aa113046142eb5115cf2fc9157854d0ffe1.zip";
      src = fetchurl {
        url = "https://github.com/csukuangfj/espeak-ng/archive/ed530aa113046142eb5115cf2fc9157854d0ffe1.zip";
        hash = "sha256-5OJiy+NPf+IfkfG6M5fyco4fMOr7rnhT8rdTqe0T8N0=";
      };
    }
    {
      name = "kaldi-native-fbank-1.22.3.tar.gz";
      src = fetchurl {
        url = "https://github.com/csukuangfj/kaldi-native-fbank/archive/refs/tags/v1.22.3.tar.gz";
        hash = "sha256-kXbMZvx84e34XPNVsG4yDFfbYpffdCd/V1GDRoiTz2E=";
      };
    }
    {
      name = "simple-sentencepiece-0.7.tar.gz";
      src = fetchurl {
        url = "https://github.com/pkufool/simple-sentencepiece/archive/refs/tags/v0.7.tar.gz";
        hash = "sha256-F0ioIgYKNbqp9mCfhO/I61TcDnS57OPYI2e3EZ/cda8=";
      };
    }
    {
      name = "kaldifst-1.8.0.tar.gz";
      src = fetchurl {
        url = "https://github.com/k2-fsa/kaldifst/archive/refs/tags/v1.8.0.tar.gz";
        hash = "sha256-PyR7flokCQcSAvXivGIABg9mcowKNEPAOSOtJyPgQLM=";
      };
    }
    {
      name = "kaldi-decoder-0.3.0.tar.gz";
      src = fetchurl {
        url = "https://github.com/k2-fsa/kaldi-decoder/archive/refs/tags/v0.3.0.tar.gz";
        hash = "sha256-ufNM+0/TsTRBAO6tee9NN6oVliJ0ueMFbeNFAh92obA=";
      };
    }
    {
      name = "cargs-1.0.3.tar.gz";
      src = fetchurl {
        url = "https://github.com/likle/cargs/archive/refs/tags/v1.0.3.tar.gz";
        hash = "sha256-3bolvTXpxsdbxwbBJgAbjOjghNQO83BQ5qppY+g264s=";
      };
    }
    {
      name = "piper-phonemize-f3ff95afc03640bc1399e113e83361192a2fafb4.zip";
      src = fetchurl {
        url = "https://github.com/csukuangfj/piper-phonemize/archive/f3ff95afc03640bc1399e113e83361192a2fafb4.zip";
        hash = "sha256-2cyk4r3H1t2N/7lqRmgoPb0/d6nBlKPlMMHo66lAal0=";
      };
    }
    {
      name = "openfst-1.8.5-2026-07-09.tar.gz";
      src = fetchurl {
        url = "https://github.com/csukuangfj/openfst/archive/refs/tags/v1.8.5-2026-07-09.tar.gz";
        hash = "sha256-L/cSoylS/LAdNREhpryMz0/cayqgbOjfKzCV3t1RjA4=";
      };
    }
    {
      name = "hclust-cpp-2026-02-25.tar.gz";
      src = fetchurl {
        url = "https://github.com/csukuangfj/hclust-cpp/archive/refs/tags/2026-02-25.tar.gz";
        hash = "sha256-jxTgJMcJ1zr7QK5pyyLeS3Pbpny85A8uUYgT2oE5q1Y=";
      };
    }
    {
      name = "asio-asio-1-24-0.tar.gz";
      src = fetchurl {
        url = "https://github.com/chriskohlhoff/asio/archive/refs/tags/asio-1-24-0.tar.gz";
        hash = "sha256-y8qroPZnInh7Gnwzr+G++zoBK1rzrX2n/w9rjJt6ils=";
      };
    }
    {
      name = "websocketpp-b9aeec6eaf3d5610503439b4fae3581d9aff08e8.zip";
      src = fetchurl {
        url = "https://github.com/zaphoyd/websocketpp/archive/b9aeec6eaf3d5610503439b4fae3581d9aff08e8.zip";
        hash = "sha256-E4UTXt6Bkaf7757ICZ48Wmc9SN8MFDlYIWzRaQVn9YM=";
      };
    }
    {
      name = "kaldi-native-fbank-1.22.4.tar.gz";
      src = fetchurl {
        url = "https://github.com/csukuangfj/kaldi-native-fbank/archive/refs/tags/v1.22.4.tar.gz";
        hash = "sha256-JX/qY5WFym7gCGBJO7nXqzJIi4pUB//kNMHzYepUX64=";
      };
    }
    {
      name = "utf8proc-2.12.0.tar.gz";
      src = fetchurl {
        url = "https://github.com/JuliaStrings/utf8proc/archive/refs/tags/v2.12.0.tar.gz";
        hash = "sha256-9WQBHTiyiI1YPVELCOaf+hWqEXFV2xubSe8d/h+iURE=";
      };
    }
  ];
in
sherpa-onnx.overrideAttrs {
  inherit version;
  src = fetchFromGitHub {
    owner = "k2-fsa";
    repo = "sherpa-onnx";
    tag = "v${version}";
    hash = "sha256-rcs6RFyQujOvm3pNuA8AxzwEluF5/Ei1XQowYaq+bGc=";
  };
  # 2.0.1 dropped the espeak-ng-for-piper cmake file this patch edits.
  patches = [ ];
  preConfigure = lib.concatMapStringsSep "\n" (d: "cp ${d.src} ./${d.name}") cache;
}
