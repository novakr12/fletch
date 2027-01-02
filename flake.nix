{
  description = "Fletch — fast command palette, app launcher, clipboard hub, and script runner";

  inputs = {
    nixpkgs.url = "github:NixOS/nixpkgs/nixpkgs-unstable";
  };

  outputs =
    { self, nixpkgs }:
    let
      systems = [
        "x86_64-linux"
        "aarch64-linux"
      ];
      forAllSystems =
        f:
        nixpkgs.lib.genAttrs systems (
          system:
          f {
            pkgs = import nixpkgs { inherit system; };
          }
        );
      cargoToml = builtins.fromTOML (builtins.readFile ./Cargo.toml);
    in
    {
      packages = forAllSystems (
        { pkgs }:
        let
          runtimeLibs = with pkgs; [
            wayland
            libxkbcommon
            xorg.libX11
            xorg.libXcursor
            xorg.libXi
            xorg.libXrandr
            vulkan-loader
            libGL
          ];
          runtimeLibPath = pkgs.lib.makeLibraryPath runtimeLibs;
          fletch = pkgs.rustPlatform.buildRustPackage {
            pname = "fletch";
            version = cargoToml.package.version;
            src = self;

            cargoLock.lockFile = ./Cargo.lock;
            doCheck = false;

            nativeBuildInputs = with pkgs; [
              makeWrapper
              pkg-config
            ];

            buildInputs = runtimeLibs;

            postInstall = ''
              install -Dm644 packaging/linux/io.github.novakr12.Fletch.desktop \
                "$out/share/applications/io.github.novakr12.Fletch.desktop"
              install -Dm644 packaging/linux/io.github.novakr12.Fletch.metainfo.xml \
                "$out/share/metainfo/io.github.novakr12.Fletch.metainfo.xml"
              install -Dm644 assets/fletch.svg \
                "$out/share/icons/hicolor/scalable/apps/io.github.novakr12.Fletch.svg"
              install -Dm644 packaging/linux/fletch.service \
                "$out/lib/systemd/user/fletch.service"
              substituteInPlace "$out/lib/systemd/user/fletch.service" \
                --replace-fail "/usr/bin/fletch" "$out/bin/fletch"
              install -Dm644 LICENSE "$out/share/licenses/fletch/LICENSE"
            '';

            postFixup = ''
              wrapProgram "$out/bin/fletch" \
                --set FLETCH_NIX_LD_LIBRARY_PATH "${runtimeLibPath}" \
                --prefix LD_LIBRARY_PATH : "${runtimeLibPath}" \
                --suffix PATH : "${pkgs.lib.makeBinPath [ pkgs.wl-clipboard ]}"
            '';

            meta = with pkgs.lib; {
              description = "Fast command palette, app launcher, clipboard hub, and script runner";
              homepage = "https://github.com/novakr12/fletch";
              license = licenses.agpl3Plus;
              platforms = platforms.linux;
              mainProgram = "fletch";
            };
          };
        in
        {
          inherit fletch;
          default = fletch;
        }
      );

      apps = forAllSystems (
        { pkgs }:
        {
          default = {
            type = "app";
            program = "${self.packages.${pkgs.stdenv.hostPlatform.system}.default}/bin/fletch";
          };
        }
      );

      devShells = forAllSystems (
        { pkgs }:
        {
          default = pkgs.mkShell {
            inputsFrom = [ self.packages.${pkgs.stdenv.hostPlatform.system}.default ];
            packages = with pkgs; [
              cargo
              rustc
              rustfmt
              clippy
            ];
          };
        }
      );
    };
}
