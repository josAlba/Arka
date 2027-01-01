## Descargas

| Sistema | Fichero |
|---|---|
| macOS 13+ (Apple Silicon e Intel) | `Arka_*_universal.dmg` |
| Windows 10/11 (x64) | `Arka_*_x64-setup.exe` |
| Linux x64 (cualquier distribución) | `Arka_*_amd64.AppImage` |
| Linux x64 (Debian, Ubuntu y derivadas) | `Arka_*_amd64.deb` |
| Recuperar copias sin Arka (línea de órdenes) | `arka-restore-macos-universal`, `arka-restore-windows-x86_64.exe`, `arka-restore-linux-x86_64` |

Desde la versión 0.7.0, Arka avisa de las versiones nuevas y se actualiza desde la propia app (Ajustes → Actualizaciones). Los ficheros `*.app.tar.gz` y `latest.json` son del actualizador: no hace falta descargarlos.

> Los instaladores de Windows y Linux **no están firmados**. La app de macOS está firmada con el certificado propio de Arka (no con uno de Apple).
> - **macOS**: la primera vez, clic derecho sobre Arka → **Abrir** → **Abrir** (Gatekeeper sigue avisando de que el desarrollador no está identificado). Si dice que la app "está dañada", ejecuta `xattr -cr /Applications/Arka.app`. Cuando macOS pida acceso al llavero, pulsa **Permitir siempre**: como cada versión lleva la misma firma, el llavero ya no volverá a preguntar al actualizar.
> - **Windows**: si aparece SmartScreen, pulsa **Más información** → **Ejecutar de todas formas**.
> - **Linux (AppImage)**: `chmod +x Arka_*_amd64.AppImage && ./Arka_*_amd64.AppImage`.
> - **Linux (.deb)**: `sudo apt install ./Arka_*_amd64.deb`.
>
> En Linux, Arka guarda las contraseñas en el llavero del escritorio (Secret Service: GNOME Keyring o KWallet), que debe estar instalado y desbloqueado. El icono de la bandeja necesita AppIndicator (en GNOME, la extensión *AppIndicator*).

`arka-restore` recupera las copias (también las incrementales y las cifradas) sin instalar Arka: `arka-restore --help` (en macOS y Linux, `chmod +x` antes). Ver `RECOVERY.md` en `.arka/dedup/` de cada destino. La copia que Arka deja en `.arka/dedup/tools/` de un disco se comprueba contra `SHA256SUMS.txt` antes de ejecutarla.

Cada fichero tiene al lado su `.sha256` (y todos juntos en `SHA256SUMS.txt`) para comprobar la descarga: `shasum -a 256 -c Arka_*.dmg.sha256` en macOS, `sha256sum -c Arka_*.AppImage.sha256` en Linux o `Get-FileHash Arka_*.exe` en Windows.

Consulta el [CHANGELOG](https://github.com/josAlba/Arka/blob/main/CHANGELOG.md) para ver los cambios.
