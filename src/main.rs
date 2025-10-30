use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use reqwest::blocking::Client;
use std::env;
use std::fs::File;
use std::io::{ self, BufRead, BufReader, Write };
use std::net::ToSocketAddrs;
use std::path::Path;

const HOST_SUFFIX: &str = ".blob.core.windows.net";
const URL_PARAM: &str = "?restype=container&comp=list";
const URL_PARAM_VERSIONS: &str = "?restype=container&comp=list&include=versions";
const X_MS_VERSION: &str = "2019-12-12";

#[derive(Debug, Clone)]
struct BlobVersion {
    nombre: String,
    version: String,
    es_actual: bool,
}

fn imprimir_blobs(xml_str: &str) -> Vec<String> {
    let mut nombres_blob = Vec::new();
    let mut lector = Reader::from_str(xml_str);

    let mut buffer = Vec::new();
    let mut elemento_actual = String::new();
    let mut en_blob = false;

    loop {
        match lector.read_event_into(&mut buffer) {
            Ok(Event::Start(ref e)) => {
                let nombre = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if nombre == "Blob" {
                    en_blob = true;
                }
                elemento_actual = nombre;
            }
            Ok(Event::Text(e)) => {
                if en_blob && elemento_actual == "Name" {
                    let texto = e.unescape().unwrap().to_string();
                    println!("    - {}", texto);
                    nombres_blob.push(texto);
                }
            }
            Ok(Event::End(ref e)) => {
                let nombre = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if nombre == "Blob" {
                    en_blob = false;
                }
            }
            Ok(Event::Eof) => {
                break;
            }
            Err(e) => {
                println!("    [!] Fallo al analizar lista de blobs XML: {:?}", e);
                break;
            }
            _ => {}
        }
        buffer.clear();
    }

    nombres_blob
}

fn resolver_nombre(hostname: &str) -> bool {
    format!("{}:443", hostname).to_socket_addrs().is_ok()
}

fn obtener_versiones_blob(cuenta: &str, contenedor: &str, cliente: &Client) -> Vec<BlobVersion> {
    println!("    Verificando versiones anteriores...");
    let url_base = format!("https://{}{}/{}", cuenta, HOST_SUFFIX, contenedor);

    let respuesta = match
        cliente
            .get(&format!("{}{}", url_base, URL_PARAM_VERSIONS))
            .header("x-ms-version", X_MS_VERSION)
            .send()
    {
        Ok(r) => r,
        Err(_) => {
            println!("    [!] Fallo al conectar para verificar versiones.");
            return Vec::new();
        }
    };

    if respuesta.status() != 200 {
        println!("    [!] Fallo al obtener versiones (HTTP {})", respuesta.status());
        return Vec::new();
    }

    let texto_xml = match respuesta.text() {
        Ok(texto) => texto,
        Err(_) => {
            println!("    [!] Fallo al leer el texto de respuesta.");
            return Vec::new();
        }
    };

    let mut versiones = Vec::new();
    let mut lector = Reader::from_str(&texto_xml);

    let mut buffer = Vec::new();
    let mut elemento_actual = String::new();
    let mut nombre_actual = String::new();
    let mut version_actual = String::new();
    let mut es_version_actual = false;
    let mut en_blob = false;

    loop {
        match lector.read_event_into(&mut buffer) {
            Ok(Event::Start(ref e)) => {
                let nombre = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if nombre == "Blob" {
                    en_blob = true;
                    nombre_actual.clear();
                    version_actual.clear();
                    es_version_actual = false;
                }
                elemento_actual = nombre;
            }
            Ok(Event::Text(e)) => {
                if en_blob {
                    let texto = e.unescape().unwrap().to_string();
                    match elemento_actual.as_str() {
                        "Name" => {
                            nombre_actual = texto;
                        }
                        "VersionId" => {
                            version_actual = texto;
                        }
                        "IsCurrentVersion" => {
                            es_version_actual = texto.to_lowercase() == "true";
                        }
                        _ => {}
                    }
                }
            }
            Ok(Event::End(ref e)) => {
                let nombre = String::from_utf8_lossy(e.name().as_ref()).to_string();
                if nombre == "Blob" && !version_actual.is_empty() {
                    versiones.push(BlobVersion {
                        nombre: nombre_actual.clone(),
                        version: version_actual.clone(),
                        es_actual: es_version_actual,
                    });
                    en_blob = false;
                }
            }
            Ok(Event::Eof) => {
                break;
            }
            Err(_) => {
                println!("    [!] Fallo al analizar XML de versiones.");
                break;
            }
            _ => {}
        }
        buffer.clear();
    }

    if !versiones.is_empty() {
        println!("    [*] Se encontraron {} blobs versionados:", versiones.len());
        for (i, v) in versiones.iter().enumerate() {
            let bandera = if v.es_actual { "(actual)" } else { "" };
            println!("      {}. {} @ version {} {}", i + 1, v.nombre, v.version, bandera);
        }
    } else {
        println!("    No se encontraron versiones anteriores.");
    }

    versiones
}

fn descargar_prompt(cuenta: &str, contenedor: &str, versiones: &[BlobVersion], cliente: &Client) {
    loop {
        print!("    >> Ingrese el número de una versión para descargar (o presione ENTER para omitir): ");
        io::stdout().flush().unwrap();

        let mut entrada = String::new();
        io::stdin().read_line(&mut entrada).unwrap();
        let entrada = entrada.trim();

        if entrada.is_empty() {
            break;
        }

        let indice: usize = match entrada.parse::<usize>() {
            Ok(num) if num > 0 && num <= versiones.len() => num - 1,
            _ => {
                println!("    [!] Selección inválida.");
                continue;
            }
        };

        let seleccionado = &versiones[indice];
        let url = format!(
            "https://{}{}/{}/{}?versionid={}",
            cuenta,
            HOST_SUFFIX,
            contenedor,
            seleccionado.nombre,
            seleccionado.version
        );

        let nombre_archivo = format!(
            "{}.{}.bak",
            Path::new(&seleccionado.nombre).file_name().unwrap().to_string_lossy(),
            &seleccionado.version[..(6).min(seleccionado.version.len())]
        );

        println!("    [+] Bajando archivo: {}", nombre_archivo);

        match cliente.get(&url).header("x-ms-version", X_MS_VERSION).send() {
            Ok(r) if r.status() == 200 => {
                match r.bytes() {
                    Ok(bytes) => {
                        if let Ok(mut archivo) = File::create(&nombre_archivo) {
                            if archivo.write_all(&bytes).is_ok() {
                                println!("    [*] Fin.");
                            } else {
                                println!("    [!] Fallo al escribir archivo.");
                            }
                        } else {
                            println!("    [!] Fallo al crear archivo.");
                        }
                    }
                    Err(_) => println!("    [!] Fallo al leer bytes de respuesta."),
                }
            }
            Ok(r) => println!("    [!] Fallo al descargar (HTTP {})", r.status()),
            Err(_) => println!("    [!] Error de conexión durante descarga."),
        }
    }
}

fn descargar_prompt_actual(
    cuenta: &str,
    contenedor: &str,
    nombres_blob: &[String],
    cliente: &Client
) {
    loop {
        print!("    >> Ingrese el número de un blob actual para descargar (o presione ENTER para omitir): ");
        io::stdout().flush().unwrap();

        let mut entrada = String::new();
        io::stdin().read_line(&mut entrada).unwrap();
        let entrada = entrada.trim();

        if entrada.is_empty() {
            break;
        }

        let indice: usize = match entrada.parse::<usize>() {
            Ok(num) if num > 0 && num <= nombres_blob.len() => num - 1,
            _ => {
                println!("    [!] Selección inválida.");
                continue;
            }
        };

        let nombre = &nombres_blob[indice];
        let url = format!("https://{}{}/{}/{}", cuenta, HOST_SUFFIX, contenedor, nombre);

        let nombre_archivo = Path::new(nombre).file_name().unwrap().to_string_lossy().to_string();

        println!("    [+] Descargando a: {}", nombre_archivo);

        match cliente.get(&url).header("x-ms-version", X_MS_VERSION).send() {
            Ok(r) if r.status() == 200 => {
                match r.bytes() {
                    Ok(bytes) => {
                        if let Ok(mut archivo) = File::create(&nombre_archivo) {
                            if archivo.write_all(&bytes).is_ok() {
                                println!("    [*] Descarga exitosa.");
                            } else {
                                println!("    [!] Fallo al escribir archivo.");
                            }
                        } else {
                            println!("    [!] Fallo al crear archivo.");
                        }
                    }
                    Err(_) => println!("    [!] Fallo al leer bytes de respuesta."),
                }
            }
            Ok(r) => println!("    [!] Fallo al descargar (HTTP {})", r.status()),
            Err(_) => println!("    [!] Error de conexión durante descarga."),
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let argumentos: Vec<String> = env::args().collect();

    if argumentos.len() != 2 {
        eprintln!("Uso: {} <archivo>", argumentos[0]);
        eprintln!("  archivo: El archivo con las cuentas y contenedores");
        eprintln!("           Formato: cuenta:contenedor o cuenta");
        return Ok(());
    }

    let cliente = Client::builder().timeout(std::time::Duration::from_secs(10)).build()?;

    let archivo = File::open(&argumentos[1])?;
    let lector = BufReader::new(archivo);

    let regex_cuenta = Regex::new(r"[^a-z0-9]").unwrap();
    let regex_contenedor = Regex::new(r"[^a-z0-9\-]").unwrap();

    for linea in lector.lines() {
        let linea = linea?.trim().to_string();

        if linea.is_empty() || linea.starts_with('#') {
            continue;
        }

        let (cuenta_almacenamiento, nombre_contenedor) = if linea.contains(':') {
            let partes: Vec<&str> = linea.split(':').collect();
            (partes[0].to_string(), partes[1].to_string())
        } else {
            (linea.clone(), linea.clone())
        };

        if
            regex_cuenta.is_match(&cuenta_almacenamiento) ||
            cuenta_almacenamiento.len() < 3 ||
            cuenta_almacenamiento.len() > 24
        {
            println!("[!] Nombre de cuenta de almacenamiento inválido {}, omitiendo.", cuenta_almacenamiento);
            continue;
        }

        if nombre_contenedor != "$web" {
            if
                regex_contenedor.is_match(&nombre_contenedor) ||
                nombre_contenedor.contains("--") ||
                nombre_contenedor.len() < 3 ||
                nombre_contenedor.len() > 63
            {
                println!("[!] Nombre de contenedor inválido {}, omitiendo.", nombre_contenedor);
                continue;
            }
        }

        let fqdn = format!("{}{}", cuenta_almacenamiento, HOST_SUFFIX);
        if !resolver_nombre(&fqdn) {
            continue;
        }

        let url_base = format!("https://{}/{}", fqdn, nombre_contenedor);

        let respuesta = match
            cliente
                .get(&format!("{}{}", url_base, URL_PARAM))
                .header("x-ms-version", X_MS_VERSION)
                .send()
        {
            Ok(r) => r,
            Err(_) => {
                println!("[!] No se pudo conectar a {}", fqdn);
                continue;
            }
        };

        match respuesta.status().as_u16() {
            200 => {
                let texto_xml = respuesta.text()?;
                println!("\n[+] Válido: {}:{}", cuenta_almacenamiento, nombre_contenedor);
                println!("    Objetos blob actuales:");
                let nombres_blob = imprimir_blobs(&texto_xml);

                if !nombres_blob.is_empty() {
                    for (i, nombre) in nombres_blob.iter().enumerate() {
                        println!("      {}. {}", i + 1, nombre);
                    }
                    descargar_prompt_actual(
                        &cuenta_almacenamiento,
                        &nombre_contenedor,
                        &nombres_blob,
                        &cliente
                    );
                }

                let versiones = obtener_versiones_blob(
                    &cuenta_almacenamiento,
                    &nombre_contenedor,
                    &cliente
                );
                if !versiones.is_empty() {
                    descargar_prompt(
                        &cuenta_almacenamiento,
                        &nombre_contenedor,
                        &versiones,
                        &cliente
                    );
                }
            }
            403 => {
                println!(
                    "[!] {}:{} existe pero el acceso está denegado (403).",
                    cuenta_almacenamiento,
                    nombre_contenedor
                );
            }
            404 => {
                continue;
            }
            codigo => {
                println!("[?] Respuesta inesperada: {} de {}", codigo, fqdn);
            }
        }
    }

    Ok(())
}
