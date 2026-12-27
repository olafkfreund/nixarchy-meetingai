# NVIDIA Parakeet TDT 0.6B v3 (INT8, sherpa-onnx offline nemo transducer) as
# fixed-output derivations, so the daemon never needs the network at run time.
# Pinned to a Hugging Face commit: the GitHub release asset of the same name is replaced in place.
{
  lib,
  fetchurl,
  linkFarm,
}:

let
  repo = "https://huggingface.co/csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";
  rev = "47ae16ffe8296c615b38407145d645adf5f9e8c0";
  files = {
    "README.md" = "sha256-cBozdeP+dzCNKAxnPTQUYWLS8WArRPl9mQhuP1N6ERk=";
    "bpe.vocab" = "sha256-QdXnGzWRZC7/CIFR79es1OdQEkzABUyLqfoyRRh6SAQ=";
    "decoder.int8.onnx" = "sha256-AiKoYUcpnU3ukO35W20Tgn7bQq2LfJzwslgvAwk3wLU=";
    "encoder.int8.onnx" = "sha256-Jpw4GbMzlcmoW2ivpjeNdstSzLLzjLnmVyhcI+Ch6+g=";
    "joiner.int8.onnx" = "sha256-y9AvNpbplElwER+0OdnD/TZagDdFZfE/K5xwB9JT/Jg=";
    "test_wavs/de.wav" = "sha256-NtPEhFuYCKFlaiouktiEWQ4tuUOJ5v5VlkMpGuDNNxA=";
    "test_wavs/en.wav" = "sha256-FIuTa0POfFRqhm5k2gWfBFiu4tZeYX8W6dlPBujZntY=";
    "test_wavs/es.wav" = "sha256-Sf0s+kti23BoFDxYKzXenTHsJzNJXs42ERBRMdId4Gw=";
    "test_wavs/fr.wav" = "sha256-tZvkNJuS00T7kDZ3Fl6vRpQCXRqxGcYIcm7LyzFktSg=";
    "tokens.txt" = "sha256-1YVEZ56kvGrFY9H1Ret9R0vWz6Rn8KbiwdwcfTfjw10=";
  };
  self =
    (linkFarm "parakeet-model-tdt-0.6b-v3-int8" (
      lib.mapAttrs (
        path: hash:
        fetchurl {
          url = "${repo}/resolve/${rev}/${path}";
          inherit hash;
        }
      ) files
    )).overrideAttrs
      {
        passthru = {
          encoder = "${self}/encoder.int8.onnx";
          decoder = "${self}/decoder.int8.onnx";
          joiner = "${self}/joiner.int8.onnx";
          tokens = "${self}/tokens.txt";
        };
        meta = {
          description = "NVIDIA Parakeet TDT 0.6B v3, INT8 ONNX bundle for sherpa-onnx";
          homepage = "https://huggingface.co/nvidia/parakeet-tdt-0.6b-v3";
          # Attribution required: "NVIDIA Parakeet TDT 0.6B v3, CC-BY-4.0".
          license = lib.licenses.cc-by-40;
        };
      };
in
self
