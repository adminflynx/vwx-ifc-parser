# Formato .vwx: notas de ingeniería inversa

Documento vivo. Cada hecho marcado **Confirmado** debe tener una prueba con un archivo real.

## 1. Lo confirmado

| Offset | Tamaño | Contenido | Estado | Fuente |
|---|---|---|---|---|
| 0 | 14 | Desconocido | Por investigar | |
| 14 | variable | Texto ASCII `VectorWorks <versión>` (p. ej. `VectorWorks 11`) | Confirmado públicamente | [PRONOM fmt/1141](https://pronom.nationalarchives.gov.uk/fmt/1141) |

Implementado en `crates/vwx-binary/src/header.rs`.

## 2. Modelo de datos conocido (por el SDK, no por el binario)

Esto no dice cómo se guarda en disco, pero sí qué tenemos que encontrar.

* **Objetos** con un número de tipo fijo (`GetTypeN`): 2 línea, 3 rectángulo, 5 polígono,
  11 grupo, 15 instancia de símbolo, 16 definición de símbolo, 21 polilínea, 24 extrusión,
  25 polígono 3D, 31 capa, 40 malla, 47 formato de registro, 48 registro, 68 muro,
  71 losa/columna/cara de techo, 83 techo, 84 sólido CSG, 86 objeto plug-in, 94 clase,
  95 sólido, 97 material/textura, 111 curva NURBS, 113 superficie NURBS, 122 viewport.
  Tabla completa en `crates/vwx-model/src/object_type.rs`.
  Fuente: [VS:GetTypeN](https://developer.vectorworks.net/index.php/VS:GetTypeN).
* **Registros**: un formato (tipo 47) define campos tipados; cada objeto puede tener
  instancias (tipo 48). Tipos de campo: 1 entero, 2 booleano, 3 real, 4 texto,
  7 coordenada, 20 ángulo, 21 área, 22 volumen, 23 clase, 24 material, etc.
  Fuente: [Apéndice E](https://developer.vectorworks.net/index.php/VS:Function_Reference_Appendix_E).
* **Objetos plug-in** (puertas, ventanas, muros cortina...): sus parámetros son un registro
  oculto con el nombre del plug-in. Además pueden guardar bloques binarios propios
  identificados por un código de 4 caracteres en la lista auxiliar del objeto.
  Fuente: [SDK:User Data](https://developer.vectorworks.net/index.php/SDK:User_Data).
* **Coordenadas** internas en milímetros (`WorldCoord`), puntos 2D/3D en `f64`,
  matrices de transformación por objeto. Fuente: [SDK:Types](https://developer.vectorworks.net/index.php/SDK:Types).
* **Capas** de diseño y de hoja comparten el tipo 31; se distinguen por una variable
  del objeto (1 diseño, 2 hoja).
* **IFC**: el Data Manager adjunta entidad IFC y property sets a los objetos con el
  mismo mecanismo que los registros (hipótesis a confirmar en el binario).

## 3. Preguntas abiertas, en orden

1. ¿El cuerpo del archivo está comprimido o cifrado? (`vwx entropy`, `vwx streams`)
2. ¿Qué son los 14 bytes iniciales? ¿Longitudes, offsets, banderas, orden de bytes?
3. ¿Cómo se delimitan los objetos? Buscar el número de tipo (2, 3, 31, 68...) junto a
   longitudes al añadir un solo objeto.
4. ¿Dónde están las tablas de nombres (capas, clases, formatos de registro)?
   (`vwx find --text`)
5. Codificación de coordenadas: dibujar valores reconocibles (1234.5 mm) y buscarlos
   con `vwx find --number`.
6. Codificación de registros y property sets IFC.
7. Geometría de objetos paramétricos (muros, losas, plug-ins): ¿se guarda la geometría
   resultante o solo los parámetros?

## 4. Bitácora

| Fecha | Archivo(s) | Hallazgo |
|---|---|---|
| 2026-11-28 | (ninguno aún) | Investigación pública: no existe especificación ni parser abierto. Solo la firma en el offset 14. |
