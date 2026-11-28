# vwx-ifc-parser

Lector en Rust de archivos Vectorworks (`.vwx`) construido por ingeniería inversa,
para extraer la estructura completa del documento (capas, pisos, clases, registros,
property sets IFC, objetos y geometría) y alimentar un generador de IFC.

El formato `.vwx` es propietario y no tiene especificación pública. Lo que ya está
confirmado y lo que falta se documenta en [`docs/FORMAT.md`](docs/FORMAT.md).

## Crates

| Crate | Qué hace |
|---|---|
| `vwx-model` | Modelo de datos neutro del documento (`Document`, `Layer`, `Class`, `RecordFormat`, `IfcData`, `Object`, `Geometry`). Unidades en mm. Serializable a JSON. |
| `vwx-binary` | Lectura del binario: cabecera, contenedor (cuerpo sin comprimir o Snappy por trozos), registros de objetos, y herramientas de análisis (cadenas, entropía, búsqueda de números, diff byte a byte). |
| `vwx-cli` | Binario `vwx` para estudiar archivos desde la terminal. |

## Uso de la CLI

```sh
cargo run -p vwx-cli -- info archivo.vwx            # resumen
cargo run -p vwx-cli -- header archivo.vwx          # cabecera decodificada
cargo run -p vwx-cli -- summary archivo.vwx         # capas, clases, formatos de registro y objetos
cargo run -p vwx-cli -- summary archivo.vwx --json  # lo mismo como JSON (modelo vwx-model)
cargo run -p vwx-cli -- names archivo.vwx           # tabla de nombres del documento
cargo run -p vwx-cli -- types archivo.vwx           # cuántos objetos hay de cada tipo
cargo run -p vwx-cli -- records archivo.vwx --type 68 --strings   # registros (p. ej. muros)
cargo run -p vwx-cli -- body archivo.vwx cuerpo.bin  # cuerpo descomprimido
cargo run -p vwx-cli -- strings archivo.vwx         # textos ASCII y UTF-16
cargo run -p vwx-cli -- streams archivo.vwx --extract out/   # bloques zlib/gzip
cargo run -p vwx-cli -- entropy archivo.vwx         # mapa de entropía
cargo run -p vwx-cli -- find archivo.vwx --text "Muros-Exteriores"
cargo run -p vwx-cli -- find archivo.vwx --number 1234.5     # coordenadas en f64
cargo run -p vwx-cli -- diff vacio.vwx una_capa.vwx  # qué bytes cambiaron
cargo run -p vwx-cli -- hex archivo.vwx --offset 0x0 --len 256
```

## Archivos de ejemplo

El método de trabajo depende de series de archivos mínimos que difieren en un solo
cambio. El protocolo está en [`docs/SAMPLES.md`](docs/SAMPLES.md). Los archivos
privados van en `samples/private/`, que git ignora. Hay 67 archivos públicos de
GitHub (VW13 a VW31) usados como corpus; las pruebas de `tests/corpus.rs` los usan si están.

## Desarrollo

```sh
cargo test
cargo clippy --all-targets
```
