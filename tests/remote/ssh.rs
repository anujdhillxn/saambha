use super::*;
use std::{fs,os::unix::fs::PermissionsExt,path::Path,process::Command};

fn script(path:&Path,text:&str){
 fs::write(path,text).unwrap();
 fs::set_permissions(path,fs::Permissions::from_mode(0o755)).unwrap();
}

pub(crate) async fn ssh_invalid(args:&[&str],spec:&str){
 let work=prepare_work(&[]);
 let bin=work.path().join("test-bin");
 fs::create_dir_all(&bin).unwrap();
 script(&bin.join("ssh"),"#!/bin/sh\ntouch \"$HOME/contacted\"\nexit 1\n");
 match App::start_with_args(work,"claude",&[],args).await{
 Ok(_)=>panic!("{spec}: expected rejection of {args:?}, started instead"),
 Err(e)=>{
 let contacted=e.work.path().join("contacted").exists();
 let stderr=fs::read_to_string(e.work.path().join("stderr.txt")).unwrap_or_default();
 assert!(!contacted && e.exited.is_some_and(|s|s.code().is_some_and(|c|c!=0))&&!stderr.trim().is_empty(),
 "{spec}: {args:?} expected nonzero with reason before SSH, got {:?}, contacted={contacted}, stderr={stderr}",e.exited);
 }
 }
}

/// SRV-7
#[tokio::test]
async fn invalid_flags(){
 let host=word();
 let profile=prepare_work(&[]);
 let ca=profile.path().join("ca.pem");
 for args in [&["--ssh",""][..], &["--ssh",&host,"--remote-port","0"], &["--ssh",&host,"--remote-port",&word()], &["--ssh",&host,"--connect","https://localhost"], &["--ssh",&host,"--ca",ca.to_str().unwrap()], &["--ssh",&host,"server"], &["--ssh",&host,"settings"]]{
 ssh_invalid(args,"SRV-7").await;
 }
}

fn read(dir:&Path,name:&str)->String{fs::read_to_string(dir.join(name)).unwrap_or_default()}
fn live(dir:&Path,name:&str)->Vec<i32>{
 read(dir,name).lines().filter_map(|s|s.parse().ok()).filter(|&pid|pid>1&&support::running(pid)).collect()
}
struct Cleanup<'a>(&'a Path);
impl Drop for Cleanup<'_>{
 fn drop(&mut self){
 for file in ["tunnels","servers"]{
 for pid in live(self.0,file){let _=Command::new("kill").arg(pid.to_string()).status();}
 }
 }
}

async fn launch(root:&Path, port:&str, explicit:bool, flags:&[&str])->App{
 let work=prepare_work(&[]);
 let dir=work.path();
 let cert=Command::new(concat!(env!("CARGO_MANIFEST_DIR"),"/../scripts/gen_certs.sh")).arg(dir).output().unwrap();
 assert!(cert.status.success(),"SRV-8: independent client CA setup failed: {cert:?}");
 let bin=dir.join("test-bin");
 fs::create_dir_all(&bin).unwrap();
 let ssh=bin.join(if explicit{word()}else{"ssh".into()});
 script(&ssh,include_str!("../support/ssh.py"));
 let remote=root.join(if explicit{word()}else{"saambha".into()});
 script(&remote,&format!(r#"#!/bin/sh
echo "$@" >> "$HOME/invocations"
case " $* " in *" server "*) echo $$ >> "$HOME/servers";; esac
exec {:?} "$@"
"#,support::binary().canonicalize().unwrap()));
 let configured=if explicit{support::free_port().to_string()}else{port.into()};
 fs::write(root.join("port"),configured).unwrap();
 let dest=format!("{}@{}",word(),word());
 let mut args=vec!["--ssh",&dest];
 if explicit{args.extend(["--ssh-bin",ssh.to_str().unwrap(),"--remote-bin",remote.to_str().unwrap(),"--remote-port",port]);}
 args.extend_from_slice(flags);
 let ui=App::start_with_args(work,"",&[("TEST_HOST",root.to_str().unwrap()),("TEST_DEST",&dest)],&args).await.unwrap_or_else(|e|panic!("SRV-7 SRV-8: expected UI for {args:?}, got {:?} {}, SSH {}",e.exited,e.report,read(root,"calls")));
 shown(&ui,"Ready","SRV-8: SSH connection").await;
 let calls=read(root,"invocations");
 let traffic=read(root,"traffic");
 assert!(calls.contains("settings")&&traffic.lines().any(|line|line.ends_with(&format!(" {port}"))),"SRV-8: {args:?} expected remote settings and forwarded traffic to {port}, got {calls}, {traffic}, SSH {}",read(root,"calls"));
 ui
}

async fn shutdown(ui:App,root:&Path){
 let addr=ui.url.trim_start_matches("https://");
 assert!(!ui.path(HISTORY_DATABASE).exists()&&std::net::TcpStream::connect(addr).is_err(),"SRV-7: SSH UI created local history or listened at {addr}");
 let tunnels=live(root,"tunnels");
 assert!(!tunnels.is_empty(),"SRV-8: expected live tunnel before SIGTERM, got {}",read(root,"calls"));
 ui.stop();
 assert!(eventually(async ||live(root,"tunnels").is_empty()).await,"SRV-8: SIGTERM to UI left tunnels {:?}",live(root,"tunnels"));
}

/// SRV-7, SRV-8
#[tokio::test]
async fn discover_and_start(){
 let host=prepare_work(&[]);
 let root=host.path();
 let _cleanup=Cleanup(root);
 let port=support::free_port().to_string();
 let ui=launch(root,&port,false,&[]).await;
 ui.click_dot().await;
 let msg=word();
 ui.type_in_chat(&msg).await;
 answered(&ui,&msg,"SRV-8: chat on auto-started server").await;
 shutdown(ui,root).await;
 assert!(!live(root,"servers").is_empty()&&std::net::TcpStream::connect(("127.0.0.1",port.parse::<u16>().unwrap())).is_ok(),"SRV-8: expected detached server still listening on {port} after UI exit, got {}",read(root,"invocations"));
}

/// SRV-7, SRV-8, SRV-9
#[tokio::test]
async fn tunnel_recovery(){
 let id=word();
 let before=word();
 let a=App::server(&[json!({"session":id,"time":1700000000,"said":word(),"reply":before})],&[],&["server"]).await;
 let path=a.path("");
 let root=path.as_path();
 let _cleanup=Cleanup(root);
 let port=a.url.rsplit_once(':').unwrap().1;
 let prompt=word();
 let ui=launch(root,port,true,&["--open-conversation",&id,"--prompt",&prompt]).await;
 shown(&ui,&before,"SRV-7: opened remote conversation").await;
 answered(&ui,&prompt,"SRV-7: remote prompt").await;
 fs::write(root.join("offline"),"").unwrap();
 let tunnels=live(root,"tunnels");
 assert!(!tunnels.is_empty(),"SRV-9: no live tunnel to interrupt: {}",a.file("calls"));
 for pid in tunnels{assert!(Command::new("kill").args(["-KILL",&pid.to_string()]).status().unwrap().success(),"SRV-9: could not kill tunnel {pid}");}
 shown(&ui,"Reconnecting…","SRV-9: tunnel killed").await;
 let missed=word();
 request(&a,"SRV-9","POST","/commands",json!({"text":missed,"async":false}),200).await;
 fs::remove_file(root.join("offline")).unwrap();
 answered(&ui,&missed,"SRV-9: missed remote exchange during outage").await;
 shown(&ui,"Ready","SRV-9: reconnected").await;
 let typed=word();
 ui.type_in_chat(&typed).await;
 answered(&ui,&typed,"SRV-9: chat after tunnel replacement").await;
 let page=get(&a,"SRV-7 SRV-9",&format!("/conversations/{id}/exchanges")).await;
 for msg in [prompt,missed,typed]{assert!(page.to_string().contains(&msg),"SRV-7 SRV-9: expected {msg} in remote {id}, got {page}");}
 shutdown(ui,root).await;
}

/// SRV-8
#[tokio::test]
async fn initial_ssh_failure() {
    let work = prepare_work(&[]);
    let ssh = work.path().join(word());
    script(&ssh, "#!/bin/sh\ntouch \"$HOME/contacted\"\necho 'host unavailable' >&2\nexit 255\n");
    let host = word();
    let args = ["--ssh", &host, "--ssh-bin", ssh.to_str().unwrap()];
    match App::start_with_args(work, "claude", &[], &args).await {
        Ok(_) => panic!("SRV-8: SSH to {host} failed, expected exit, UI started"),
        Err(e) => {
            let contacted = e.work.path().join("contacted").exists();
            let stderr = read(e.work.path(), "stderr.txt");
            assert!(contacted && e.exited.is_some_and(|s| s.code().is_some_and(|c| c != 0))
                && !stderr.trim().is_empty(),
                "SRV-8: SSH to {host} exits 255, expected nonzero with reason; contacted={contacted}, got {:?}, stderr={stderr}", e.exited);
        }
    }
}
