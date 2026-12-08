# Formato .vwx: notas de ingeniería inversa

Documento vivo. Cada hecho marcado **Confirmado** debe tener una prueba con un archivo real.

## 1. Lo confirmado

Verificado con 66 archivos públicos de GitHub guardados por Vectorworks 13 (2008)
a 31 (2026). La lista de archivos usados está en `samples/private/public/MANIFEST.tsv`
(fuera de git). Las pruebas `crates/vwx-binary/tests/corpus.rs` lo comprueban.

### 1.1 Estructura general

```text
0x00        Cabecera, 0x98 bytes, BIG-ENDIAN
0x94        Bloque de prefijo, longitud = valor u32 de 0x00, LITTLE-ENDIAN
            (preferencias del documento: unidades, vista previa JPEG, etc.)
0x94+rev    Cuerpo:
              VW2016 a VW2019: registros sin comprimir
              VW2021 en adelante: trozos [u32 LE longitud][flujo Snappy "raw"]
              hasta el final del archivo; cada trozo se descomprime a 1 MiB
              (uno con un objeto grande puede ser mayor)
```

### 1.2 Cabecera (big-endian)

| Offset | Tipo | Contenido |
|---|---|---|
| 0x00 | u32 | Revisión de formato = longitud del bloque de prefijo (0x858 VW13, 0x8a8 VW21, 0x9c0 VW23, 0x9d4 VW24, 0x9e0 VW26+; la disposición nueva de los registros empieza en 0x9e0) |
| 0x04 | u32 | Siempre 0 |
| 0x08 | u32 | Siempre 0x94 (offset del prefijo) |
| 0x0C | u16 | Longitud N del bloque de identificación (32) |
| 0x0E | N bytes | Textos separados por NUL: `VW<creado> VW<guardado>` y código de licencia |
| 0x36 | u16 | Versión interna (0x92 VW13 … 0xe4 VW31) |
| 0x3A | texto | `VectorWorks` |
| 0x46 | 3 × u8 | Versión de la aplicación que guardó: mayor, menor, parche (31 = 2026) |
| 0x50 | u32 | Número de build |
| 0x54 | u32 | Tamaño total del archivo |
| 0x58, 0x5C | u32 | Desconocidos |
| 0x62 | texto | `BUILD: n` |
| 0x8C | u32 | Contador pequeño, desconocido |
| 0x94 | u32 LE | Repite el valor de 0x00, ya en little-endian |

Nota de privacidad: el código de licencia identifica la instalación que guardó el archivo.

### 1.2b Unidades (bloque de prefijo)

El bloque de prefijo (desde 0x94 del archivo) guarda las unidades de pantalla en
`B` = 0x118 desde la revisión 0x9e0 y en 0x10C antes (VW2018 y VW2019):

| Desde B | Contenido |
|---|---|
| +0x00 | `f64` unidades por pulgada: 25,4 mm, 2,54 cm, 0,0254 m, 1 pies y pulgadas |
| +0x08 | `f64` factor de área (0,0254² para m², 1/144 para pies²) |
| +0x10 | `f64` factor de volumen (0,0254³, 1/1728) |
| +0x18 | `u16` 2 en pies y pulgadas, si no 0 |
| +0x1A | nombre de la unidad, UTF-16LE hasta NUL, 42 bytes ("Millimeters", "Feet & Inches", "ミリメートル") |
| +0x44 | marca de la unidad, UTF-16LE hasta NUL ("mm", "cm", "m", `"`) |

Corpus: 55/55 archivos VW2018+ con marca y factor coherentes (27 mm, 21 pies y
pulgadas, 3 cm, 4 m). Las coordenadas del cuerpo siguen siempre en mm.

### 1.2c Georreferencia (aux 76 `GRef`)

Registro auxiliar con FourCC `GRef` (bytes `feRG`). En 0x60 un `u32` con la longitud
de un grupo de valores; cada valor es `u32` longitud + bytes (texto UTF-16LE con BOM,
números `f64`): bandera, **latitud**, **longitud** y elevación del punto de referencia,
tres banderas, y las **coordenadas proyectadas x, y, z** de ese punto (VW2026 añade a
veces un número más). Comprobado en WallTest: (−33,85806, 151,21485) da
(334861,36, 6252148,30) en GDA2020 / MGA zona 56, que es la proyección de ese punto.
Después vienen otras entradas, el nombre del sistema en algunos archivos ("British
National Grid/OSGB 1936") y el **WKT** del sistema (texto de varias líneas); el EPSG es
el último `AUTHORITY["EPSG", …]` del WKT (7856, 27700). Los archivos de bedlam tienen
el sistema elegido pero el punto en Greenwich y x, y en 0, es decir sin ubicar. Falta:
el ángulo al norte verdadero, que no aparece en estos 10 archivos.

### 1.3 Registros del cuerpo

El cuerpo descomprimido es una secuencia plana de registros que lo cubre exactamente
(comprobado en los 51 archivos VW2016+). Cabecera común, little-endian:

| Offset | Tipo | Contenido |
|---|---|---|
| 0x00 | u32 | Longitud del registro, incluido este campo |
| 0x04 | u32 | Siempre 0 |
| 0x08 | u32 | 0x05792CA4 (72 %) o 0. Siempre presente en los registros con 0x2F terminado en 1 y tras un marcador de fin de lista (62783 de 62841); mezclado en los registros de datos. Significado desconocido |
| 0x0C | u32 | Siempre 0 |
| 0x10 | u64 | Dirección guardada, distinta de cero cuando el registro **tiene lista de hijos** (182797 de 183295 registros con hijos; 117 sin hijos). La referencia 0x26 de los hijos difiere de ella en múltiplos de 0x288 |
| 0x18 | u8 | 0, salvo en los marcadores de fin (tipo 0), donde varía (no es la cuenta de la lista) |
| 0x19 | u8 | **Tipo de objeto**, misma numeración que `GetTypeN` |
| 0x1A | u32 | Índice en la tabla de nombres (nombre del objeto; índice dentro del tipo en clases y formatos) |
| 0x1E | u8 | 0; 8 en 377 de 1372 sólidos CSG, 0x40 en unos pocos objetos 2D |
| 0x1F | u8 | Banderas (0x40, 0x41, 0x48, 0xC0) |
| 0x20 | u16 | Índice de clase (tabla de nombres) en objetos dibujables |
| 0x22 | u16 | Siempre 0 |
| 0x24 | i16 | Varía en los objetos dibujables (8, 120, −241, −129…), parece un campo de bits; desconocido |
| 0x26 | u64 | Referencia a la lista contenedora (dirección de memoria al guardar) |
| 0x2E | u8 | 0 (0x20 en 0,1 %) |
| 0x2F | u8 | Nibble bajo: 1 en objetos gráficos, capas y clases; 2 en registros de datos (aux 76, registros 48, recursos); los grupos tienen ambos. Nibble alto 0, 1 o 2 (más a menudo 1), desconocido |
| 0x30 | u16 | Siempre 0 |
| 0x32 | i32 | 0 en el 97 %; −1, valores pequeños (1, 9, 410, 6854…) y, con el bit alto, 0x80000146/0x80000147 en todos los objetos 2D de la capa de corte de Payne, los que están en un plano vertical (sección 1.7): probablemente la referencia a su plano, sin localizar todavía |
| 0x36 | u16 | 0 (salvo 18 registros) |

Corpus de la tabla: 897164 registros de VW2016 en adelante.

Tipos vistos y confirmados por su contenido: 2 línea, 3 rectángulo, 5 polígono,
6 arco, 11 grupo, 16 definición de símbolo, 21 polilínea, 24 extrusión, 31 capa,
47 formato de registro (contiene los nombres de campo, p. ej. `IFC_UUID`,
`DoorWidth`), 48 registro, 49 script del documento (texto Python), 51 paleta de
scripts, 68 muro, 84 sólido CSG, 86 objeto plug-in, 94 clase, 119 relleno de imagen.

El tipo 76 es un bloque de datos auxiliares con una etiqueta de 4 caracteres en
0x50 (`TDMD`, `NCLS`, `NCVS`, `TSPC`...). Es el tipo más frecuente. Los
registros de tipo 0 y longitud 0x58 parecen marcadores de fin de lista.

VW13 (2008) usa otra disposición de registros; queda fuera por ahora.

### 1.4 Tabla de nombres (tipo 55)

Los nombres de clases, formatos de registro, estilos de muro, tipos de línea,
símbolos, etc. están en un único registro de tipo 55, indexados por el número
que cada registro guarda en 0x1A (u32).

* VW2021+: `u32 count` en 0x58, luego `count × { u32 índice, u32 bytes, nombre UTF-16LE }`.
* VW2018: `u32 count`, 12 bytes, `count × { u32 índice, 8 bytes }`, 4 bytes,
  luego `count × { u32 bytes, nombre UTF-16LE }`.
* VW2016: otra disposición, pendiente.

Las capas sin entrada en la tabla llevan su nombre al final de su propio registro:
`u32 bytes, nombre UTF-16LE, relleno de ceros`.

### 1.5 Formatos de registro (47) y registros (48)

Ver `crates/vwx-binary/src/recordfmt.rs`. Resumen:

* Formato: en el offset de carga `P` (0x48 en VW2018, 0x50 en VW2021+) hay
  `u32 N`; los campos empiezan en `P+0x10`, 136 bytes cada uno:
  `u16 tipo, u16 offset del valor, u16, u16, nombre UTF-16LE de 64 unidades`.
  El registro mide exactamente `P + 0x10 + N×136`.
* Tipos de campo vistos y su ranura (medida por la distancia entre offsets en todos
  los formatos del corpus): 1 entero (4), 2 booleano (2), 3 real (10), 4 texto (8),
  7/10/11 coordenadas, 20 ángulo, 21 área, 22 volumen (10), 8/9/14/18/19 menús y
  textos (8); 16, 23 clase, 24 material, 25 relleno, 26 estilo de línea, 29 textura
  y 30 símbolo son referencias `i32` (4, −1 = ninguna); 27 grosor de línea `u8` (1)
  y 28 color `u16` (2). Leer materiales y texturas como texto hacía fallar los 7200
  bytes del registro `Door` de VW2025+ (672 campos); con las ranuras correctas
  todos los plug-ins del corpus tienen nombre y parámetros (8528/8528).
* Registro: `u32 índice del formato` en `P`; bloque de valores en `P+6` (VW2018)
  o `P+8` (VW2021+); cada campo en su offset; los textos son
  `u32 longitud en bytes, u32 offset desde el inicio del bloque` hacia una zona de
  cadenas UTF-16LE al final del registro.

**IFC**: los datos del Data Manager usan este mismo mecanismo. Los formatos
`NNA_TIfc<Entidad>` / `NNA_Ifc<Entidad>` marcan la entidad IFC y guardan el
`IFC_UUID`; los `NNA_Pset_*` (y otros `NNA_*` con campos `prmN_name`, `prmN_type`,
`prmN_value`) guardan los property sets como tríos de texto. Ejemplo real: un muro
con `IfcWallStandardCase`, su GUID y `Pset_WallCommon.IsExternal = 1`.

**Tipo de cada propiedad (`prmN_type`, entero):** el byte bajo es el tipo del valor,
según los valores del corpus: 1 atributo de entidad (`ObjectPlacement`,
`OwnerHistory`), 2 real, 3 booleano guardado como 0 / −1 (el `TRUE` de Pascal), 4
entero, 5 entero escrito como real (`NumberOfRiser` "8.0000000000"), 7 texto, 8
enumeración (`PredefinedType` "GUARDRAIL"). Los bits 0x4000 y 0x8000 son banderas sin
identificar (0x4000 va en casi todos los valores vacíos). El modelo convierte cada
valor según ese tipo (antes "−1" salía como entero y "11" de un texto como número).

**Property sets propios (`CPST`, bytes `TSPC`):** registro aux con el XML
`CustomPSetsData` (UTF-16LE con BOM tras unos `u32` de longitud): cada
`<CustomPSet enabled name>` tiene `<Field name>` con `<DataType>` (`IfcText`,
`IfcBoolean`, `IfcReal`, `IfcInteger`…) y `<Unit>` (0 en todo el corpus). No hay más
secciones. Corpus: 19 archivos, 38 conjuntos y 912 propiedades, en
`Document::custom_property_sets`. Los nombres se guardan tal cual, a veces con un
tabulador al final (`IssueDate&#x9;`).

Corrección: en VW2021+ el bloque de valores no empieza en P+8 sino en **P+6+N**:
tras el índice del formato hay un `u16` con el número de campos N y un byte de
bandera por campo. El P+8 de antes solo funcionaba con formatos de 2 campos (los
`NNA_TIfc*`), así que muchos registros (parámetros de plug-ins, Spotlight) no se
leían. En VW2018 no hay bytes de bandera (P+6).

Parámetros de plug-ins: los formatos de parámetros de plug-ins (y de herramientas y
shaders) cuelgan de la lista de un registro de tipo 57; los formatos normales y los
del Data Manager cuelgan de otras listas (tipos 76 y 92). El registro de un objeto
cuyo formato está en esa lista es su registro de parámetros: el modelo lo pone en
`plugin_name` y `parameters` (una puerta de VW2018 trae 327 parámetros). Corpus:
8364/8528 objetos plug-in con nombre y parámetros.

### 1.6 Jerarquía

Cada registro guarda en 0x26 (u64) una referencia a su contenedor (son direcciones
de memoria de cuando se guardó el archivo). Los hijos de un objeto aparecen justo
después de él con su propia referencia de contenedor, y la lista se cierra con un
registro de tipo 0 y longitud 0x58 que repite esa referencia. Así se reconstruye
el árbol: capa → objetos → registros adjuntos (`document::parents`). Las puertas
aparecen como hijos del muro que las contiene.

### 1.7 Geometría 2D (líneas, rectángulos, óvalos, arcos, polígonos, polilíneas)

**Importante:** los puntos 2D se guardan como **(y, x)** y las cajas como
(arriba, izquierda, abajo, derecha), el orden de `Point` y `Rect` de QuickDraw
heredado de MiniCAD. Los ángulos de los arcos van en sentido horario desde el norte.
En las tablas de esta sección el primer valor de cada par se llama "x" por
comodidad (es el orden guardado); `geometry::decode` ya entrega coordenadas de
planta (x este, y norte, ángulos antihorarios desde el este). Las matrices 3D, en
cambio, van en (x, y, z) normales. Prueba: la traslación 3D de los objetos plug-in
cae en el centro de su caja leída como (arriba, izquierda, abajo, derecha), y 1627
de 1820 extrusiones encajan en su caja solo con el intercambio (ver 1.9).

Después del bloque de atributos, los objetos dibujables guardan su extensión en
`G` = 0x68 (revisión de formato 0x9e0, VW2021, en adelante) o 0x60 (antes: 0x9c0
de VW2018 y 0x9d4 de VW2019). Lo que cuenta es la **revisión de formato**, no la
versión que guardó: un VW2022 que exporta a formato 2018 escribe la disposición
vieja. **VW2019 (0x9d4) usa la disposición de VW2018:** en la única muestra de VW2019
(marionette) todas las líneas, rectángulos, arcos, polígonos, polilíneas, textos,
loci y extrusiones se leen con los offsets de 2018 y ninguno con los nuevos. Antes
el umbral era 0x9d4 y esa muestra salía casi vacía. En este documento "VW2019+"
significa revisión 0x9e0 en adelante. Todo en `f64`, en mm.

| Desde G | Contenido |
|---|---|
| +0x00 | Línea (2): x1, y1, x2, y2. Otros: caja como x máx, y mín, x mín, y máx |
| +0x24 | Rectángulo (3): esquina x, y; dirección x, y (+0x34); lado a lo largo de la dirección (+0x44); lado a lo largo de la perpendicular (y, −x) (+0x4C). En formato 2018, 4 bytes antes |
| +0x24 | Óvalo (4): el mismo marco que el rectángulo; la elipse va inscrita. Un círculo sale como arco de 360° |
| +0x28 | Arco (6): punto final x, y; punto inicial (+0x38); centro (+0x48); ángulo inicial y barrido en grados (+0x58, +0x60), antihorario. En formato 2018, 4 bytes antes |
| +0x26 | Polígono (5): u16 número de vértices; vértices (x, y) desde +0x28. En formato 2018, +0x22 y +0x24 |
| +0x26 | Polilínea (21): u16 número de vértices; vértices de 36 bytes desde +0x28 (2018: +0x22 y +0x24) que terminan justo al final del registro |

Vértice de polilínea (36 bytes): `f64 x`, `f64 y`, `u8` banderas (0x80: el tramo que
sale de este vértice se dibuja), `u8` tipo (0 esquina, 1 Bézier, 2 cúbico, 3 arco,
4 radio, igual que `GetPolylineVertex`), 2 bytes basura, `f64` radio, 8 bytes. La
polilínea se toma como cerrada si el último vértice tiene la bandera 0x80 (hipótesis
que cuadra con todas las muestras). Los vértices de radio son arcos que pasan por el
vértice: dos esquinas y dos vértices de radio r forman un círculo de radio r. La caja
de una polilínea con Bézier es la de sus puntos de control, no la de la curva. El
modelo guarda los vértices tal cual (`Geometry::Path`) y una teselación en `points`.

La dirección del rectángulo no siempre es unitaria (VW2026 escribe (0, 90) para un
lado vertical), así que se normaliza. Los lados llevan signo. Cada decodificación se
valida contra la caja: las cuatro esquinas o todos los vértices deben caer en ella.

**Capas guardadas en una vista 3D.** La capa guarda la rotación de su vista: 9 `f64`
(por filas) en 0x15C del registro de capa (0x168 desde la revisión 0x9e0); es la
identidad en las capas en planta. Si no es la identidad, la geometría 2D sigue en el
plano de la capa, pero la **caja guardada es la de la vista**: los puntos de planta
`(x, y, 0)` pasados por la traspuesta de la matriz, cuyas dos primeras coordenadas
recorren la caja en orden de planta. Cuentan los vértices de rectángulos y polígonos
y las cuatro esquinas de la caja en planta de los arcos: un círculo de radio 25,4 en
vista isométrica tiene caja de 71,84 × 41,48, la de su cuadrado de 50,8. Así se
validan (`geometry::decode_in_view`) las capas "2d Ground plan" de Payne.

Corpus (VW2018+): líneas 15040/15040, rectángulos 4978/5292, óvalos 108/116,
polígonos 3727/3774, arcos 113903/114285, polilíneas 27255/27255, textos 49717/49727,
loci 48779/48779. Casi todo lo que falta (297 rectángulos y 376 arcos) está en la
capa "2d Section of theatre" de Payne: la vista de la capa es la misma, pero las cajas
cuadran con los objetos puestos en un plano vertical (planta `(x, y)` → `(x, 0, y)`).
Falta saber dónde guarda el objeto ese plano; el registro (176 bytes) no tiene más
datos y la cabecera solo difiere en el `u32` de 0x32 (9 en planta, 0x80000146 en el
corte).

### 1.8 Muros rectos (tipo 68)

| VW2019+ | VW2018 | Contenido |
|---|---|---|
| 0x9E | 0x90 | inicio x, y (`f64`) |
| 0xAE | 0xA0 | fin x, y |
| 0xBF | 0xB0 | espesor (en VW2019+ va tras un byte extra, sin alinear) |
| 0xC7 | 0xB8 | tres pares (z superior, z inferior) absolutos: general, inicio y fin; iguales en casi todas las muestras |

La caja de los muros está a menudo desactualizada, así que no sirve para validar.
Los muros encadenados comparten puntos (el fin de uno es el inicio del siguiente),
lo que confirma los campos. Los muros de primer piso de floor-plan dan superior
6550 e inferior 3550 bajo una capa a 3550. El modelo da el eje como `Line` y el
cuerpo como `Extrusion` centrada en el eje, con altura = superior − inferior y una
traslación z = inferior − elevación de la capa. **Alineación:** los puntos
guardados son siempre el eje central; en todos los muros con caja válida la caja
encaja con un muro centrado en esa línea, nunca solo a un lado; no se encontró
un campo de alineación que cambie la geometría guardada. El cuerpo real, con
uniones y recortes, está en el sólido CSG hijo (sección 1.15).

**Componentes (tipo 69).** La lista de capas es un registro tipo 69 hijo del muro
(VW2026), o del estilo de muro (tipo 127) cuyo índice de nombre está en el `u32` en
0xF7 del muro (VW2019+). También cuelga de losas (71), plug-ins (86) y estilos 102 y
107. Tiene un `u16` con el número de capas y luego capas de tamaño fijo. Cada capa
empieza con su nombre (UTF-16, 64 unidades; tras el NUL queda basura de memoria) y
lleva `u16` función (0 otra, 1 portante, 2 aislamiento, 3 acabado interior,
4 acabado exterior, 5 cámara de aire; deducido de los nombres y clases de 205
capas y confirmado con `GetComponentFunction` de la referencia de VectorScript), `u32` clase, `u32` material (índices de la tabla de nombres) y
dos `f64`: el borde exterior y el interior, medidos desde el eje y positivos a la
izquierda del sentido de dibujo.

| Versión | Número de capas | Tamaño de capa | Bordes |
|---|---|---|---|
| VW2026 | 0x50 | 0x128 (y 2 bytes al final) | +0x9A, +0xA2 |
| VW2022 | 0x48 o 0x50 | 0x118 o 0x11C | +0x8A o +0x8E |

Como la posición cambia, se busca la que hace que las capas cubran el muro, es
decir que el borde interior de cada una sea el exterior de la siguiente. Así se
leen también las de VW2018 (Theater, 5 capas de 295,3 mm). La clase y el material
van 8 y 4 bytes antes del borde exterior. Resultado: en 265 de 265 muros las capas
suman el espesor (26 muros con varias capas). El lado se confirmó con las mallas
Parasolid de cada capa: el ladrillo de 110 mm de WallTest queda entre +15 y +125.
Los muros sin estilo traen una sola capa sin nombre.

**Aberturas.** Las puertas, ventanas y símbolos insertados en un muro son hijos
del muro, con su origen sobre el eje y su eje x a lo largo del muro (en los 81
casos del corpus). El modelo les pone `opening`: muro anfitrión, distancia a lo
largo del eje hasta el centro, ancho, alto y antepecho. El vano bruto no se guarda
como ancho y alto: se obtiene de `RoughOpeningArea` y `RoughOpeningPerimater`
(raíces de x² − (P/2)·x + A, el ancho es la más cercana a `Width`), porque según la
versión suma al `Width` de la hoja las holguras (`LeftShimGap`/`RightShimGap`,
bedlam: 762 → 787,4) o dos veces `JambWidth` (Theater VW2018: 12192 → 12230,1). Las
puertas arrancan en la base del muro; en las ventanas `Elevation` es el dintel o el
antepecho según `ElevationSetAt`. Comprobado contra el cuerpo Parasolid del muro:
los dos lados y el dintel de las 81 aberturas son vértices de la malla. Los
símbolos (`Bedlam Door`) y los `WallFeature` (rebajes) no tienen parámetros de
tamaño: su vano se lee del propio cuerpo del muro. Las jambas son los planos de
vértices más cercanos a cada lado de la inserción, y el antepecho y el dintel son
las alturas comunes a las dos jambas que no son la base ni la coronación del muro.
Así salen las 8 puertas `Bedlam Door` (800 × 2300 con antepecho 400, centradas en
el origen del símbolo, que está a media altura del vano) y los 2 rebajes.

**Muros curvos (tipo 89).** Solo hay dos, en Theater (VW2018): inicio (y, x) en
0x90, fin en 0xA0, centro en 0xB0, ángulo inicial en 0xC0 y barrido en 0xC8 (grados,
en el marco guardado, del punto final al inicial en sentido antihorario), espesor
en 0xD4 y tres pares (superior, inferior) desde 0xDC como en los rectos. Los dos
extremos quedan a la misma distancia del centro (29482,8) y el ángulo más el
barrido llevan de uno al otro, lo que confirma los campos; el contorno coincide con
los vértices de la malla Parasolid. El modelo da el eje como `Arc` y el cuerpo como
`Extrusion` de un sector de corona. Para VW2019+ se supone el mismo bloque 0xE más
adelante, como en los rectos, sin muestra; el registro solo se acepta si pasa la
comprobación de radio y barrido.
En el archivo WallTest los muros no encajan con su caja; falta ver si hay una
matriz del contenedor (ver 1.9).

### 1.8b Capas (tipo 31)

Tras la caja de la capa (termina en 0x1FC; 0x1F0 en VW2018/2019) viene un bloque
cuyo largo depende de la versión que guardó, no de la revisión de formato: 18 bytes
hasta VW2024, 36 en VW2025 y 34 en VW2026. Termina en un campo X (`f64`, casi
siempre 1000; 1219,2 en Theater, 1250 en WallTest) seguido de `u16` 1, y la escala
es el `f64` en X + 0x6C (142 de 143 capas). Elevación y altura de muro por defecto
van en X − 0x10 y X − 8 (0x20E y 0x216 en VW2026). Confirmado en floor-plan
(VW2026): las capas "FF" están a 3550 y las "GF" a 0. **VW2025** (bloque de 36
bytes, X en 0x220) las guarda en las mismas posiciones absolutas 0x20E y 0x216, es
decir X − 0x12 y X − 0xA: en bedlam-fringe (VW2025) "Stage" está a 400, "First
Floor" a 3550 (con sus muros con base absoluta 3550), "Rig" y "Lighting" a 4400, y
la altura de muro por defecto es 3000. Leerlas en X − 0x10 daba números
desnormalizados (3,5e−310), que ahora se descartan. En el bloque de 18 bytes de
las versiones anteriores esas dos posiciones caen en los últimos 16 bytes, que son
cero en las 62 capas del corpus (ninguna capa elevada): se leen igual, sin
confirmar con un valor distinto de cero. Las z de los objetos son
relativas a la elevación de su capa. Antes se leía 0x20E en todo VW2019+, lo que
en archivos de VW2022/2024 tomaba X (1000) como elevación.
**Tipo de capa:** `u16` en X + 0x2E: 1 = diseño, 2 = hoja, en todas las versiones
(0x23C en VW2022, 0x230 en VW2018). Las 16 capas con 2 son las numeradas como
hojas ("1 Full Stage Conversion", "[Sheet Title]"); las capas de hoja también
tienen la caja infinita. El número de hoja va antes del título al final del
registro (cadena con su largo); el modelo solo guarda el título.
**Visibilidad de capas y clases:** `i16` como `GetLVis`/`GetCVis` de VectorScript
(0 visible, −1 oculta, 2 gris), en 0xD8 de la capa (0xCC antes de la revisión 0x9e0)
y en 0xB6 de la clase (0xAE antes). Ocultas en el corpus: 56 capas (escaneos,
anotaciones, puntos de foco, todos los pasos menos dos de un tutorial de Marionette)
y 76 clases ("Sketch-*", "NonPlot", "非出力" = no imprimir, "Seating-*"); gris, una
clase. La clase "None" es visible en los 37 archivos que la nombran, y cada archivo
tiene al menos una capa visible (en la muestra de Ladybug, solo la capa de hoja).
**Piso de la capa:** `u32` en 0xF4 = índice en la tabla de nombres del piso (0 =
sin piso). En los cuatro archivos con pisos (VW2025 y VW2026) todas las capas con
valor distinto de cero nombran un piso: 38/38, 33 a la misma elevación del piso y 5
más arriba, en un nivel del piso ("Rig" a 4400 sobre "FF" a 3550, "Structure -
Control" a 3400 sobre "First Floor" a 2650). La elevación de la capa es absoluta.

### 1.8c Pisos (aux 76 `STRY`)

Registros auxiliares (tipo 76) con FourCC `STRY` (bytes `YRTS` en 0x50), hijos de
una lista `STRL` que cuelga de la lista de formatos (57). Nombre: índice en 0x1A.
En 0x64 un `u32` L con el largo de un bloque UTF-16LE que empieza en 0x68 con el BOM
`ff fe` y guarda el sufijo del piso hasta un NUL. Luego `u32` 8 en 0x68 + L y la
elevación `f64` en 0x6C + L. El resto es constante (`02 00 12 00 00 00 04 00 …`).
Ejemplos: floor-plan y bedlam-fringe GF (sufijo 1, 0), StageLevel (2, 400), FF (3,
3550); bedlam-v2 Floor Level (0, −400), Stage Level (1, 0), First Floor (2, 2650).
El modelo los da ordenados de abajo arriba (`IfcBuildingStorey`).

### 1.8d Viewports (tipo 122)

Dibujos colocados en capas de hoja (45 en el corpus, de VW2018 a VW2026, todos en
una capa de hoja). Desplazamientos desde el nombre del viewport, un campo UTF-16LE
de 64 unidades en `N` = 0x136 (VW2026) o 0x130 (VW2025), ambos con revisión 0x9e0,
y 0x124 antes de 0x9e0. Cuál de los dos vale se decide por la matriz de vista: la
que tiene filas unitarias.

| Campo | Desplazamiento |
|---|---|
| Nombre (UTF-16LE, 64 unidades) | `N` |
| Número de dibujo (UTF-16LE, 32) | `N` + 0x80 |
| Vista: giro 3x3 `f64`, por filas | `N` + 0x108 (planta = identidad) |
| Escala (denominador `f64`, 1:50 = 50) | `N` + 0x1AE (0x19C antes de 0x9e0) |
| Cantidad de capas y de clases, `u16` cada una | `N` + 0x220 (0x20A antes de 0x9e0) |

Tras las cantidades, una entrada de 8 bytes por capa y luego por clase: `u32`
índice en la tabla de nombres, `i16` visibilidad (0 visible, −1 oculta, 2 gris,
como `GetLVis`) y un `u16` de banderas. Las entradas cierran el registro justo, lo
que valida las cantidades (45/45). Todas las capas nombradas son de diseño.

La caja en el papel son cuatro `f64` en 0x68 (0x60 antes de 0x9e0): arriba,
izquierda, abajo, derecha, en milímetros de la hoja. Incluye el rótulo del dibujo.

Hijos: dos grupos (11) que se distinguen por el FourCC de un aux (76) entre sus
hijos: `onna` (anotaciones, en coordenadas de la hoja) y `porc` (recorte: una
figura, en coordenadas de diseño). 39 viewports traen recorte (los 6 sin él son de
VW2018). En 10 de 22 viewports en planta, el ancho del recorte dividido por la
escala coincide con el de la caja; en los otros la caja es mayor (rótulo, o vista
no recortada). Otros aux hijos (`brop`, `lhdr`, `lgdr`) y los hijos de tipo 123 y
124 no están decodificados.

### 1.9 Matrices y extrusiones (tipo 24)

Algunos objetos guardan su sistema local como cuatro ternas `f64` (x, y, z): las
imágenes de los ejes locales x, y, z y el origen, es decir
`mundo = x·i + y·j + z·k + origen`. La parte 3x3 es siempre ortonormal.

| Tipo | VW2019+ | VW2018 |
|---|---|---|
| Instancia de símbolo (15) | 0x96 | 0x8A |
| Extrusión (24), barrido (34), sólido CSG (84) | 0xCC | 0xC0 |
| Objeto plug-in (86) | 0xF0 | 0xE4 |
| Sólido (95) | 0x94 | 0x88 |

Las capas (31) también tienen un bloque así en 0x168 (0x15C), casi siempre la
identidad; cuando no lo es parece la vista 3D guardada, no una transformación de la
capa, así que no se aplica.

Símbolos: la instancia (15) nombra su definición con el índice de la tabla de
nombres en 0x8E (0x82 en VW2018); 969/969 instancias del corpus se resuelven. Los
objetos de una definición (16) son sus hijos; el modelo los lista en
`symbol_definitions[].children` y quedan sin capa.

La matriz lleva del sistema del objeto al de su **padre**: la caja guardada de un
objeto está en el sistema del padre. Por eso las piezas de puertas y ventanas
(plug-ins dentro de muros) parecían estar "en coordenadas locales": lo están, y hay
que componer las matrices de los ancestros (`Document::world_transform`).

Extrusión: profundidad a lo largo del z local en 0xAC (0xA0 en VW2018). Delante hay
una caja local (y máx, x máx, profundidad, y mín). El perfil es el primer objeto
hijo (polígono, polilínea, rectángulo o círculo) en el plano xy local; el modelo lo
mete en `Geometry::Extrusion` y quita ese hijo de la lista de objetos.

Corpus: 1627/1820 extrusiones encajan en su caja guardada; casi todas las demás
tienen perfil circular (aproximado con 64 lados). Falta saber si grupos y muros
tienen matriz propia.

### 1.10 Losas, columnas y caras de techo (tipo 71)

Espesor `f64` en 0xCC (0xC0 en VW2018) y z **absoluta** de la cara inferior en
0xD4 (0xC8): en floor-plan las losas de primer piso de 500 de espesor están en 3050
bajo una capa a 3550, y las de planta baja de 100 en −100. El perfil es el primer
hijo 2D, como en las extrusiones; el modelo da una `Extrusion` con una traslación z
relativa a la capa. Cada losa trae además un grupo y un sólido CSG hijos (parece la
representación 3D calculada). Corpus: 121/121, todas con su `IfcSlab` del Data Manager.
**Componentes:** una lista 69 hija de la losa, con la misma disposición que las de
muro (sección 1.8), medida desde el plano medio. En el corpus todas las losas sin
estilo traen un solo componente sin nombre tan grueso como la losa (149/149); 6
listas de estilo por defecto traen un marcador de 2 unidades (0 a −2) y se
descartan porque no suman el espesor. Los techos (83) usan la misma lista (1 en el
corpus).
**Estilos de losa (107) y de techo (102):** cada archivo trae uno de cada tipo sin
nombre (el predeterminado, hijo de la raíz). El archivo de Marionette (VW2019) trae
además cuatro estilos de losa con nombre en una lista de recursos (92), con su lista
69 propia: "土間コンクリート-1" tiene dos capas (hormigón de 150, función 1 portante, y
poliestireno extruido de 50, función 2 aislante), "スラブスタイル-2" dos capas de 150 y
200. Los estilos con nombre (muro, losa y techo) salen en `Document::styles`. Una losa
no guarda el índice de nombre de su estilo como `u32` ni `u16` en su registro ni en sus
hijos (las losas de ese archivo las crea Marionette y no traen lista propia), así que
la referencia losa → estilo sigue sin localizar.
**Techos (83):** el único del corpus (SkatePark2) cuelga de la capa y tiene como hijos
un borde (82), su lista 69 y cuatro caras de techo (71) que se leen como losas
inclinadas (perfil, espesor 180, matriz y malla); cada cara tiene a su vez otra 71 hija
con la misma extrusión y sin malla, que el escritor IFC no debe exportar dos veces.

### 1.11 Polígonos 3D (25), mallas (40) y caras de malla (41)

Coordenadas 3D en marco normal (x, y, z), sin el cambio de ejes de lo 2D.

- **Polígono 3D (25):** los vértices son los últimos 24·N bytes del registro
  (tres `f64` cada uno). N es el `u16` justo antes de ellos en VW2019+ y el `u16`
  en 0x82 en VW2018. Corpus: 108/113 (los 5 restantes son registros truncados).
- **Malla (40):** `u32` con el número de vértices en 0xD0 (0xC4 en VW2018), seguido
  de vértices de 28 bytes (tres `f64` y 4 bytes de banderas) que cierran el registro.
- **Cara de malla (41):** hijos de la malla. Índices `u32` con base 1 al final del
  registro; la cuenta es el `u16` previo (VW2019+) o el de 0x82 (VW2018). El modelo
  junta las caras en la `Mesh` del ancestro. Corpus: 55/55 mallas con caras.

### 1.12 Sólidos CSG (84) y caché de sólido (114)

- **Operación:** un byte en 0x171 (0x17D en VW2019+), justo después de la matriz
  (0xC0/0xCC + 96 bytes) y 0x51 bytes de relleno. 1 = unión, 2 = intersección,
  3 = diferencia (el primer hijo es la base: la caja del resultado coincide con la
  suya), 26 = sólido sin historial, 16/17/19 = operaciones de un solo operando
  (probablemente empalme, chaflán y vaciado; parámetros sin decodificar).
- **Operandos:** los hijos sólidos en orden de flujo (extrusiones, barridos, otros
  CSG, plug-ins, polígonos 3D). El modelo da `Geometry::Boolean { operation,
  operands }` con los ids; el escritor IFC debe emitir `IfcBooleanResult` y no
  exportar los operandos aparte. Corpus: 209 binarios, 202 con dos o más operandos.
- **Sin historial (26):** muros, losas y plug-ins llevan un CSG así como cuerpo 3D
  calculado. No tiene operandos; el cuerpo vive en un hijo de tipo 114.
- **Tipo 114:** directorio de 14 entradas `{u16 etiqueta, u32 desplazamiento}`
  (0xFFFF = libre), precedido por `{u16, u32 tamaño total}`, en 0x60 (0x4E en
  VW2019+); los datos empiezan 0x5A después del directorio (tras 6 bytes en cero).
  Los desplazamientos son relativos al directorio. Secciones: 0 =
  vértices `f64` x, y, z (24 bytes); 13 y 14 = polilíneas de alambre `{u16 n,
  u32 primer vértice}`; 19 = Parasolid XT binario (`PS\0\0\03: TRANSMIT FILE
  created by modeller`). La caché es solo alambre (aristas), no caras; el sólido
  real se lee del XT de Parasolid (sección 1.15).
  El directorio no siempre va en 0x60: se busca entre 0x30 y 0x80 como el par
  `{u16 tipo, 00, u32 0x5A}` (en VW2018 y anteriores la primera sección no es la
  0 y el XT es la sección 16, no la 19; `xtmesh::cache_directory`). Tras
  `base + total` quedan 6 o 7 bytes de cola. Un archivo sin ningún 114 (VW2019,
  0x9c0) recibe uno sintético (`xtwrite::empty_solid_cache`).
- **Escribir un 114** (`xtwrite::solid_cache_record`, 2026-12-08): con un 114 de
  la plantilla como molde (cabecera, etiqueta del XT y su cadena de modelador),
  se rehacen el alambre (sección 0 con los vértices de las aristas, 13 con una
  polilínea por arista) y el XT, y se reescriben el directorio y el total. El XT
  (`xtwrite::transmit_file`) es un cuerpo sólido de caras planas, una por
  triángulo de la malla: cuerpo, regiones exterior (`V`) e interior (`S`), dos
  cáscaras (la exterior sin cuerpo y con cara delantera), y por cara su lazo,
  plano, aletas y aristas (recta) y vértices (punto), con los esquemas base y
  las cadenas `next`/`previous`/`next_at_vx`. Un XT indexa hasta 65 535 nodos:
  una malla grande va en varios 114 (de a 4000 triángulos). El lector lo vuelve
  a leer con la misma malla; no se comprobó en Vectorworks.
- **Perfiles fuera de caja:** en archivos convertidos (Payne, creado en VW2010) el
  perfil de una extrusión está en el marco local pero su caja no, así que el perfil
  se lee sin la comprobación de caja. Extrusiones con perfil: 2296/2321.

### 1.13 Texto (10) y loci (17, 9)

- **Locus 2D (17):** punto guardado (y, x) en el offset de geometría; el registro
  termina ahí (0x68 + 16 bytes en VW2019+). Corpus: 38061/38061.
- **Locus 3D (9):** (x, y, z) normal en los últimos 24 bytes. Corpus: 3552/3552.
- **Texto (10)**, offsets VW2019+ (VW2018: 0xC menos): `u16` número de caracteres
  en 0xA6; ancla (y, x) en 0xA8; dirección (y, x) en 0xB8; byte de alineación
  vertical en 0xE8 (1 arriba, 2 línea base superior, 3 centro, 4 línea base
  inferior, 5 abajo) y horizontal en 0xE9 (1 izquierda, 2 centro, 3 derecha);
  tamaño en puntos `f64` en 0x108 (VW2018: `u16` entero en 0xFC). El texto UTF-16
  cierra el registro, con `\r` entre líneas. Las alineaciones se confirmaron con
  la posición del ancla dentro de la caja. Corpus: 46868/46868.

### 1.14 Barridos (34)

Matriz como las extrusiones (0xC0, 0xCC en VW2019+). Los parámetros se cuentan
desde el final del registro, igual en todas las versiones: ángulo inicial en
len−36, ángulo de segmento (solo visualización) en len−28, paso (hélice) en len−20 y
ángulo barrido en len−12, todos `f64`. Los perfiles son los hijos 2D (un perfil
cerrado, o varias líneas y arcos); se revolucionan sobre el eje y local por el
origen: con ese eje 39 de 59 barridos caen en su caja guardada (con el eje x,
ninguno). El modelo da `Geometry::Revolution`. Corpus: 59/59.

### 1.15 Parasolid XT (sección 19 del tipo 114)

Formato neutro binario de Parasolid, big-endian. Leído en
`crates/vwx-binary/src/parasolid.rs` y triangulado en `xtmesh.rs`.
Corpus: 4322/4332 cuerpos leídos; 2182 de 2259 sólidos salen como malla cerrada.

- **Cabecera:** `PS`, dos cadenas `u32` largo + texto (modelador y clave de esquema,
  p. ej. `SCH_3700192_36001_13006`: el último número es el esquema base, 13006 en
  todo el corpus), 6 bytes, luego nodos hasta el tipo 1 (o 0).
- **Nodo:** `u16` tipo; en el primer nodo de cada tipo, su esquema: `0xFF` = esquema
  base sin cambios; si no, un byte de cuenta y ediciones (`C` copia el campo base
  siguiente, `D` lo borra, `I`/`A` añaden uno, `Z` termina; los campos base
  restantes se copian). Un campo añadido: nombre (`u8` largo), `u16` clase, `u16`
  cantidad y, si la clase es 0, un byte y el carácter de tipo. Un tipo nuevo (sin
  base) trae nombre, descripción, definiciones y un byte final que marca el último
  campo como variable. Luego `u32` cuenta si hay campo variable, `u16` índice y los
  campos. Tipos: puntero `u16` (1 = nulo), `d` i32, `f` f64, `v` 3×f64, `c`/`l`/`u`
  1 byte, `n` i16. Real nulo = −31415800000000.
- **Esquemas base** usados (tabla en `parasolid.rs`): cuerpo 12, cáscara 13, cara 14,
  lazo 15, arista 16, aleta 17, vértice 18, región 19, punto 29; recta 30, círculo
  31, elipse 32, curva recortada 133, B-curva 134/136, curva sobre superficie 137,
  intersección 38; plano 50, cilindro 51, cono 52, esfera 53, toro 54, barrido 67,
  B-superficie 124/126, desfase 60 (`check:c true_offset:l surface:p offset:f
  scale:f`, sobre una B-superficie); atributos 79–84, 98; listas 70, 74. `ATTRIB_DEF` (80) base:
  `legal_owners` de 15 lógicos (los archivos nuevos lo cambian a 18); `BODY` base
  lleva un campo `i16` que los nuevos borran. Formas de hélice (anotación analítica,
  la geometría sigue en la B-curva o B-superficie): 184 colgado de 135
  (`axis_pt:v axis_dir:v point:v hand:c turns:f2 pitch:f tol:f`) y 163 colgado de
  125 (`axis_pt:v axis_dir:v hand:c turns:f2 pitch:f gap:f tol:f`); en la muestra,
  una rosca de 20 vueltas con paso 1,27 mm. Con ellas se leen los 4332 cuerpos.
- **Topología:** la aleta va del vértice de la aleta anterior (`backward`) a su
  propio `vertex` (26443 casos, ninguno al revés); recorre la curva en su sentido si
  el `sense` de la aleta y el de la curva coinciden. Las caras tienen la cara a la
  izquierda de sus lazos. `body_type` 1 = sólido, 3 = lámina.
- **Unidades y marco:** 1 unidad XT = 10 m (mm = XT × 10000; muros de 3050 × 150 mm).
  El cuerpo está en el marco del padre del objeto (incluye la matriz propia del CSG
  pero no las de sus ancestros), con z absoluta (incluye la elevación de la capa)
  cuando ningún ancestro tiene matriz. Comprobado con diferencias CSG: el resultado
  cae dentro de su operando base en 44/53 (los demás tienen el perfil de la base mal
  leído).
- **Mallas:** cada arista se muestrea una vez (rectas y círculos exactos; las
  demás curvas toman la polilínea de la caché con los mismos extremos) y cada cara
  se triangula en el plano de parámetros de su superficie: proyección en planos,
  (ángulo, altura) desenrollado en cilindros, conos, esferas y toros (dos anillos
  se unen por una costura; un anillo cierra en el polo), (u, v) en B-superficies,
  cosido por longitud de arco en caras tubulares de otras superficies, y
  proyección en el resto. Los toros son periódicos en los dos sentidos: se
  desenrolla el sentido en que dan la vuelta los lazos (eje o tubo). Después se
  parten las aristas interiores (nunca las del borde, para no romper el cierre)
  cuyo punto medio se aleja de la superficie, con puntos nuevos sobre ella.
  Triángulos cuyo centro queda sobre su superficie (tolerancia 0,1 mm + 5 % del
  lado): planos 100 %, cilindros 98,9 %, esferas 97,6 % (antes 58 %), toros 95,5 %
  (antes 54 %), B-superficies 96,6 % (antes 50 %), barridos 98,7 %.
- **Barridos (67) y desfases (60):** el barrido es S(u, t) = C(u) + t · `direction`,
  con la sección como B-curva, círculo o elipse; se construye como B-superficie de
  grado (p, 1) con el rango de t sacado de la extensión de la cara. El desfase
  suma `offset` por la normal unitaria de su B-superficie base; el signo y la
  lectura de pesos se eligen por el menor residuo de los puntos del borde.
- **B-superficies (124 → 126):** puntos de control con v variando más rápido
  (`iu · n_v + iv`; con u primero solo 484 de 1490 vértices caen en la superficie,
  con v primero 1464); racionales con peso como cuarta coordenada; nudos = valores
  distintos (128) con multiplicidades (127) que suman `n + grado + 1`, también en las
  periódicas. Los puntos del borde se invierten sobre la superficie (rejilla por
  tramo de nudos y Gauss-Newton amortiguado). El modelo
  agrega `Geometry::Mesh` al objeto dueño: 972/1000 sólidos CSG, además de
  extrusiones, plug-ins y superficies NURBS (113, como lámina). Los grupos dentro de
  muros guardan piezas y caras del muro y se omiten.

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

1. ~~Compresión del cuerpo~~ (Snappy, resuelto).
2. ~~Cabecera inicial~~ (resuelto salvo 0x58, 0x5C, 0x8C).
3. ~~Delimitación de objetos~~ (registros con longitud, resuelto).
4. Campos de la cabecera de registro entre 0x04 y 0x38: estructura descrita en la
   sección 1.3 (ceros fijos, dirección de la lista de hijos en 0x10, tipo de registro
   en el nibble bajo de 0x2F). Faltan 0x08, 0x18, 0x24, el nibble alto de 0x2F y el
   0x32, que piden archivos con estados conocidos (objeto bloqueado, seleccionado,
   oculto, en un plano de trabajo). ~~UUID del objeto~~: 16 bytes
   en 0x38, UUID v4 en orden de bytes guardado, único por archivo y estable entre
   guardados (52706 de 54219 objetos coinciden entre la copia VW2018 y la VW2022 de
   Ladybug). Es el `id` del modelo (308857/308857 objetos). No es el `IFC_UUID` del
   Data Manager, que es otro (v1); el escritor IFC debe preferir este último.
5. ~~Nombres de capas y clases~~ (tabla de nombres, resuelto para VW2018+).
6. ¿Dónde están las tablas de nombres (capas, clases, formatos de registro)?
   (`vwx find --text`)
7. Codificación de coordenadas: dibujar valores reconocibles (1234.5 mm) y buscarlos
   con `vwx find --number`.
8. ~~Registros y property sets IFC~~ (resuelto, también el XML `CustomPSetsData` y el byte
   bajo de `prmN_type`; faltan las banderas 0x4000 y 0x8000).
9. Geometría de objetos paramétricos (muros, losas, plug-ins): ¿se guarda la geometría
   resultante o solo los parámetros? En parte: muros y losas tienen sus parámetros
   decodificados; el cuerpo calculado está como Parasolid XT en el tipo 114 (secciones
   1.12 y 1.15), ya convertido a malla.
10. ~~Lectura del Parasolid XT binario~~ (resuelto, sección 1.15; barridos y
    desfases evaluados; los 4332 cuerpos se leen).
11. Parámetros de las operaciones de un operando (16, 17, 19).
12. Curvas y superficies NURBS (111, 113): ~950 de cada una, casi todas en Payne y
    SkatePark2. Las superficies ya salen como malla desde su caché 114. De las curvas
    111, 923 de 953 son hijas de una superficie 113 y tienen coordenadas en [0, 1]:
    son curvas de recorte en el espacio de parámetros, ya aplicadas en la malla. Cada
    tramo es `{u32 puntos, u32 nudos, u32 grado, u32}` seguido de los puntos
    (x, y, z, peso) y los nudos en `f64`. Falta: la cabecera previa (cambia según la
    versión) y las 30 curvas sueltas dentro de grupos.
13. Elevación de capa: confirmada en VW2025 y VW2026; hasta VW2024 se lee en
    X − 0x10, pero sigue faltando un archivo de esas versiones con capas elevadas
    (sección 1.8b).
    ~~Capas de hoja~~ (resuelto, X + 0x2E).
14. Referencia de una losa o un techo a su estilo (107, 102): hay estilos de losa con
    nombre y capas en un archivo, pero no se encontró el enlace (sección 1.10).
15. Plano de los objetos 2D de la capa de corte de Payne (sección 1.7).
16. Viewports (sección 1.8d): centro de la vista en el diseño (un par `f64` en
    0xD4/0xDC, sin confirmar), bloque constante de 6 `f64` en `N` + 0x16C, aux
    `brop`/`lhdr`/`lgdr` y tipos 123 y 124. Faltan muestras con vistas guardadas
    y configuración de página (tamaño de hoja, impresora): el corpus no permite
    ubicarlas.
17. Cotas (tipo 63): registro de 848 bytes con hijos 110, aux `TDMD`, líneas (2) y
    un grupo; puntos y valor sin decodificar.

## 4. Bitácora

| Fecha | Archivo(s) | Hallazgo |
|---|---|---|
| 2026-12-08 | 75 del corpus | Escritor del 114 y de un XT de caras planas (`xtwrite`): todo cuerpo escrito se vuelve a leer igual. Directorio del 114 buscado por forma (VW2018: XT en la sección 16). |
| 2026-12-02 | 45 viewports del corpus | Viewports (122): nombre, número, escala, vista, caja en la hoja, recorte (`porc`), anotaciones (`onna`) y visibilidad por capa y clase, 45/45. En `Document::viewports`. |
| 2026-11-30 | 19 con Data Manager | `prmN_type`: byte bajo = tipo de valor (real, booleano 0/−1, entero, texto, enumeración); valores IFC tipados. XML `CustomPSetsData` (38 conjuntos, 912 propiedades). |
| 2026-11-30 | marionette, SkatePark2 | Estilos con nombre y sus capas en `Document::styles`: 6 de losa y 30 de muro en el corpus. Techo 83: caras 71 hijas, cada una con una 71 duplicada. Referencia losa → estilo no encontrada. |
| 2026-12-02 | corpus | Estilo de cada muro (u32 en 0xF7 del registro del muro, rev ≥ 2021) en `Object::style`: 144 de 349 muros. Losas y techos siguen sin referencia al estilo. |
| 2026-11-30 | 55 VW2018+ | Visibilidad de capas (0xD8 / 0xCC) y clases (0xB6 / 0xAE): 56 capas y 76 clases ocultas. |
| 2026-11-30 | 55 VW2018+, WallTest, bedlam | Unidades de pantalla en el bloque de prefijo (0x118 / 0x10C): factor, nombre y marca, 55/55. Georreferencia (`GRef`): latitud, longitud, x, y proyectadas, WKT y EPSG (10 archivos). |
| 2026-11-30 | 76 públicos (897164 registros) | Cabecera de registro: 0x04/0x0C/0x22/0x30 siempre cero, 0x10 = dirección de la lista de hijos (presente en el 99,7 % de los registros con hijos), nibble bajo de 0x2F = objeto gráfico (1) o registro de datos (2), 0x32 marcado en los objetos de la capa de corte de Payne. |
| 2026-11-30 | marionette (VW2019), Payne | VW2019 (0x9d4) usa la disposición de VW2018 (umbral nuevo: 0x9e0). Vista 3D de la capa en 0x15C/0x168; la caja de los objetos 2D es la de esa vista. Rectángulos 88 → 94 %, polígonos 93 → 99 %, arcos 98,3 → 99,7 %, textos, loci y polilíneas 100 %. |
| 2026-11-30 | bedlam (floor-plan, fringe, v2), 76 públicos | Pisos (`STRY`): nombre, sufijo y elevación; capa → piso por el `u32` en 0xF4 (38/38 capas en o sobre su piso). Componentes de losas (149/149 suman el espesor) y techos. |
| 2026-11-30 | 9 archivos nuevos de GitHub (76 en total; uno de VW2027) | Elevación de capa en VW2025 (0x20E y 0x216, X − 0x12 y X − 0xA). Con el corpus nuevo: 5509/5509 cuerpos XT, 9393/9393 plug-ins, 121/121 aberturas; los muros sin estilo de VW2025 no tienen lista de componentes. |
| 2026-11-29 | bedlam, WallTest | Función de las capas (`u16` antes de la clase). Vanos de símbolos y rebajes leídos del cuerpo del muro: todas las aberturas con tamaño y antepecho. |
| 2026-11-29 | WallTest, Theater, bedlam | Componentes de muro (tipo 69, propio o del estilo 127): nombre, clase, material y bordes; 265/265 muros cubiertos por sus capas. |
| 2026-11-29 | bedlam, WallTest, Theater | Ranuras de campos de registro (material, textura, símbolo, clase, relleno: `i32`; color `u16`; grosor `u8`): las puertas y ventanas VW2025+ ya tienen parámetros (8528/8528 plug-ins). Aberturas en muros: posición por el eje y vano bruto por área y perímetro, 81/81 coinciden con la malla del muro. |
| 2026-11-29 | Theater (mikebru) | Nodos XT 163 y 184 = formas de hélice de superficie y curva (rosca de 20 vueltas, paso 1,27 mm): 4332/4332 cuerpos leídos. |
| 2026-11-29 | Theater, 67 públicos | Muros curvos (89): eje `Arc` y sector de corona, validados por radio. Parasolid: desfase (60) decodificado y evaluado, barridos (67) como B-superficie de grado (p, 1): 98,7 % de sus triángulos sobre la superficie; 2203/2272 cuerpos cerrados. |
| 2026-11-29 | 67 públicos de GitHub | Capas de hoja (X + 0x2E = 2, 16 capas). B-superficies evaluadas (v varía más rápido); refinamiento de mallas sobre la superficie y toros en ambos sentidos: 96,8 % de triángulos de B-superficie sobre ella (antes 50 %); 2215 cuerpos cerrados. |
| 2026-11-29 | 67 públicos de GitHub | Parasolid XT leído (4322/4332) y triangulado: mallas cerradas en 2182/2259 sólidos, 972/1000 CSG con malla. Unidades XT × 10000 = mm. Muros: los puntos son el eje central. |
| 2026-11-28 | 67 públicos de GitHub | UUID persistente de cada objeto en 0x38; ahora es el id del modelo. |
| 2026-11-28 | 67 públicos de GitHub | Capas: bloque de largo variable según la versión que guardó; escala en todas, elevación solo en VW2026 (corrige elevación 1000 falsa en VW2022/2024). |
| 2026-11-28 | 67 públicos de GitHub | Barridos: parámetros desde el final del registro y eje y local (59/59). |
| 2026-11-28 | 67 públicos de GitHub | Texto (contenido, ancla, giro, alineación, tamaño) y loci 2D/3D, todos decodificados. |
| 2026-11-28 | 67 públicos de GitHub | Sólidos CSG: operación y operandos (202/209); caché 114 con alambre y Parasolid XT; perfiles fuera de caja (2296/2321 extrusiones). |
| 2026-11-28 | 67 públicos de GitHub | Polígonos 3D (108/113), mallas con vértices y caras (55/55). |
| 2026-11-28 | (ninguno aún) | Investigación pública: no existe especificación ni parser abierto. Solo la firma en el offset 14. |
| 2026-11-28 | 67 públicos de GitHub | Inicio del bloque de valores de registros corregido (P+6+N); parámetros y nombre de los plug-ins (8364/8528). |
| 2026-11-28 | 67 públicos de GitHub | Losas: perfil, espesor y cota inferior absoluta (121/121). |
| 2026-11-28 | 67 públicos de GitHub | Elevación, altura de muro y escala de capas (VW2019+). |
| 2026-11-28 | 67 públicos de GitHub | Matrices de símbolos, barridos, sólidos; instancias de símbolo enlazadas a su definición (969/969). |
| 2026-11-28 | 67 públicos de GitHub | Los puntos 2D van en orden (y, x) y los ángulos desde el norte en sentido horario: la geometría 2D anterior salía reflejada. Matrices de extrusiones y plug-ins; extrusiones con perfil y profundidad. |
| 2026-11-28 | 67 públicos de GitHub | Muros rectos: inicio, fin, espesor y altura (267/267). |
| 2026-11-28 | 67 públicos de GitHub | Arcos, óvalos y polilíneas con vértices curvos. Algunos objetos 2D guardan puntos locales con caja global. |
| 2026-11-28 | 67 públicos de GitHub | Geometría 2D: líneas, rectángulos (también rotados) y polígonos; disposición según la revisión de formato. |
| 2026-11-28 | 67 públicos de GitHub | Formatos de registro, valores, IFC (`NNA_*`) y árbol por referencias de contenedor. |
| 2026-11-28 | 67 públicos de GitHub | Tabla de nombres (tipo 55) y nombres de capa al final del registro. |
| 2026-11-28 | 67 públicos de GitHub | Cabecera big-endian decodificada; tamaño del prefijo = revisión de formato; cuerpo Snappy en trozos desde VW2021; registros con longitud y tipo `GetTypeN` en 0x19. |
