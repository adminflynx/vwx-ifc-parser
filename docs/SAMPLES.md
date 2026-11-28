# Protocolo de archivos de ejemplo

La ingeniería inversa funciona comparando archivos casi idénticos. Crea todos con la
**misma versión de Vectorworks**, partiendo del mismo archivo vacío, cambiando **una sola
cosa** cada vez, y guardando con "Guardar como".

Anota la versión exacta (p. ej. 2025 SP2, Windows) y las unidades del documento (usar mm).

## Serie A: estructura

| Archivo | Cambio respecto al anterior |
|---|---|
| `a00_vacio.vwx` | Documento nuevo en blanco, unidades mm |
| `a00_vacio_bis.vwx` | El mismo, guardado otra vez sin cambios (para ver qué cambia solo, p. ej. fechas) |
| `a01_capa.vwx` | + una capa de diseño llamada `CAPA_PRUEBA` |
| `a02_clase.vwx` | + una clase llamada `CLASE_PRUEBA` |
| `a03_piso.vwx` | + un piso `PISO_1` con elevación 3000 mm |

## Serie B: geometría (en `a01_capa`)

| Archivo | Cambio |
|---|---|
| `b01_linea.vwx` | Línea de (0,0) a (1234.5, 0) |
| `b02_linea_movida.vwx` | La misma línea con el final en (2345.5, 0) |
| `b03_rectangulo.vwx` | Rectángulo de 1111 × 2222 mm en (0,0) |
| `b04_poligono.vwx` | Polígono de 5 vértices con coordenadas enteras reconocibles |
| `b05_extrusion.vwx` | El rectángulo extruido 3333 mm |
| `b06_muro.vwx` | Muro recto de 5000 mm, espesor 200 mm, altura 2800 mm |
| `b07_losa.vwx` | Losa rectangular 4000 × 3000 mm |
| `b08_puerta.vwx` | Puerta (plug-in) insertada en el muro |

## Serie C: datos

| Archivo | Cambio |
|---|---|
| `c01_formato.vwx` | Formato de registro `REG_PRUEBA` con campos: entero `E`=4242, real `R`=12.75, texto `T`="HOLA", booleano `B`=sí |
| `c02_registro.vwx` | El registro adjunto al rectángulo de `b03` |
| `c03_ifc.vwx` | Al muro de `b06`: entidad `IfcWall` y `Pset_WallCommon.IsExternal = TRUE` |
| `c04_pset_custom.vwx` | Un property set propio `PSET_PRUEBA` con una propiedad `P = "ADIOS"` |

Además, si se puede, exportar `b06` y `c03` a IFC desde Vectorworks para comparar valores.

Los archivos van en `samples/private/` (ignorado por git) salvo que se decida publicarlos.
