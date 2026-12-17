// //    -----------------Borrowing------------------/
// fn main() {
//     let model = String::from("qwen2.5-code:7b");
//     // print_model(&model);
//     print_model("demo-model");
//     println!("Still mine: {model}");
// }

// fn print_model(name: &str) {
//     println!("Model: {name}");
// }

//===================================================================
//               --------------Result<T,E>------------------
//
// fn check_port(port: u16) -> Result<String, String> {
//     if port == 11434 {
//         Ok("Ollama is ready".to_string())
//     } else {
//         Err("Ollama is not ready".to_string())
//     }
// }

// fn main() {
//     // match check_port(11434) {
//     //     Ok(msg) => println!("{msg}"),
//     //     Err(err) => println!("{err}"),
//     // }
//     let data = check_port(11434);
//     println!("{data:?}");
// }
// ====================================================================

// ====================================================================
//           -------------Struct + Trait---------------
// //
// #[derive(Debug)]
// struct Ollama {
//     port: u16,
// }

// trait Engine {
//     fn status(&self) -> String;
// }

// impl Engine for Ollama {
//     fn status(&self) -> String {
//         format!("Ollama is running on port {}", self.port)
//     }
// }

// fn main() {
//     let engine = Ollama { port: 11434 };
//     println!("{}", engine.status());
//     println!("{:?}", engine);
// }

fn add_word(text: &mut String) {
    text.push_str(" world");
}

fn main() {
    let mut message = String::from("hello");
    add_word(&mut message);

    // message.push_str(" world");
    println!("{message}");
}




struct ModelConnection {
    provider: String,
    model: String,
    port: u16,
}
impl ModelConnection {
    fn check(&self) -> Result<String, String> {
        if self.port == 11434 {
            Ok(String::from("Connection looks good"))
        } else {
            Err(String::from("Wrong Ollama port"))
        }
    }
}

// fn check_connection(connection: &ModelConnection) -> Result<String, String> {
//     if connection.port == 11434 {
//         Ok(String::from("Connection looks good"))
//     } else {
//         Err(String::from("Wrong ollama port"))
//     }
// }

fn main() {
    let connection = ModelConnection {
        provider: String::from("Ollama"),
        model: String::from("qwen2.5-code:7b"),
        port: 1134,
    };
    match connection.check() {
        Ok(message) => println!("{message}"),
        Err(message) => println!("{message}"),
    }
    // println!("connection status:{:?}", check_connection(connection));

    println!("Provider: {}", connection.provider);
    println!("Model: {}", connection.model);
    println!("Port: {}", connection.port);
}
