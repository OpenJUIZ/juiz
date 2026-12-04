use crate::{
    containers::{
        bind_container_function, bind_container_function_readonly, container_factory_create,
        container_process_factory_create_from_trait,
    },
    prelude::*,
    processes::process_factory_create_from_trait,
};
use image::ImageFormat;
use juiz_sdk::anyhow::{self, anyhow};
use juiz_sdk::serde_json::Map;
use pyo3::{
    exceptions::{PyModuleNotFoundError, PyTypeError, PyValueError},
    prelude::*,
    types::{PyBool, PyBytes, PyDict, PyFloat, PyInt, PyList, PyNone, PySet, PyString, PyTuple},
    IntoPyObjectExt,
};
use std::{
    collections::HashMap,
    ffi::CString,
    fs,
    path::{Path, PathBuf},
    sync::Arc,
};

// #[cfg(feature="opencv4")]
// use crate::opencv::prelude::*;

pub struct PythonPlugin {
    path: PathBuf,
    pythonpaths: Option<Vec<PathBuf>>,
}

impl std::fmt::Debug for PythonPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PythonPlugin")
            .field("path", &self.path)
            .field("pythonpaths", &self.pythonpaths)
            .finish()
    }
}

pub struct PythonContainerStruct {
    pub pyobj: Py<PyAny>,
}

/*
pub type Symbol<'lib, T> = libloading::Symbol<'lib, libloading::Symbol<'lib, T>>;
*/
impl PythonPlugin {
    /// プラグインのファイルのパス
    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    pub fn profile_full(&self) -> JuizResult<Value> {
        Ok(jvalue!({
            "path": self.path,
        }))
    }

    pub fn load(path: PathBuf, pythonpaths: Option<Vec<PathBuf>>) -> JuizResult<PythonPlugin> {
        log::trace!("【呼出】PythonPlugin::load({:?})", path);
        Ok(PythonPlugin { path, pythonpaths })
    }

    /// プラグインの Python ファイルのパスを返す。
    ///
    /// self.path は JuizObjectPlugin::new で作業ディレクトリと連結済み(CLI から読み込むときは
    /// カレントディレクトリからの相対パス)なので、作業ディレクトリをもう一度連結しない。
    /// 作業ディレクトリが相対パスだと二重に連結されてしまうため (issue #78)。
    fn full_path(&self, working_dir: &Option<PathBuf>) -> PathBuf {
        match working_dir {
            Some(_) => self.path.clone(),
            None => PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(&self.path),
        }
    }

    fn init_path(&self, working_dir: Option<PathBuf>) -> JuizResult<()> {
        let fullpath = self.full_path(&working_dir);
        let pythonpaths = self.pythonpaths.clone();
        log::debug!("【デバッグ情報】pythonpaths:{pythonpaths:?}");
        Python::attach(|py| -> PyResult<()> {
            log::trace!(
                "in get_manifest_with_name(), Python::attach called (fullpath={:?}",
                fullpath.clone()
            );
            log::debug!(
                "【デバッグ情報】プラグインが使用するPythonのバージョン情報 ({:?})",
                py.version_info()
            );
            // サブモジュールのためにルートディレクトリをpathに入れとく。
            // Windows のパスの \ がエスケープ文字として解釈されないよう、Python の raw 文字列(r"...")で埋め込む。
            let parent = fullpath.parent().unwrap().to_str().unwrap();
            let _ = run_python_code(
                py,
                &format!(
                    r#"
import sys
if not r"{parent:}" in sys.path:
    sys.path.append(r"{parent:}")
            "#
                ),
            );
            if let Some(paths) = pythonpaths {
                paths.iter().for_each(|p| {
                    let path = if p.is_absolute() {
                        p.clone()
                    } else {
                        fullpath.parent().unwrap().join(p)
                    };
                    let path_str = path.to_str().unwrap();
                    let _ = run_python_code(
                        py,
                        &format!(
                            r#"
import sys
if not r"{path_str:}" in sys.path:
    sys.path.append(r"{path_str:}")
            "#
                        ),
                    );
                });
            }
            Ok(())
        })?;
        Ok(())
    }

    fn get_component_manifest_with_name(
        &self,
        working_dir: Option<PathBuf>,
        symbol_name: &str,
    ) -> JuizResult<Value> {
        let fullpath = self.full_path(&working_dir);
        let pythonpaths = self.pythonpaths.clone();
        match Python::attach(|py| -> anyhow::Result<Value> {
            log::trace!(
                "in get_manifest_with_name(), Python::attach called (fullpath={:?}",
                fullpath.clone()
            );
            log::debug!("PythonPlugin uses python version={:?}", py.version_info());
            // サブモジュールのためにルートディレクトリをpathに入れとく。
            let parent = fullpath.parent().unwrap().to_str().unwrap();
            let _ = run_python_code(
                py,
                &format!(
                    r#"
import sys
if not r"{parent:}" in sys.path:
    sys.path.append(r"{parent:}")
            "#
                ),
            );
            if let Some(paths) = pythonpaths {
                paths.iter().for_each(|p| {
                    // Process と同じく、プラグインのファイルのあるディレクトリからの相対 (#648。前はファイルからの相対で効かなかった)
                    let path = if p.is_absolute() {
                        p.clone()
                    } else {
                        fullpath.parent().unwrap().join(p)
                    };
                    let path_str = path.to_str().unwrap();
                    let _ = run_python_code(
                        py,
                        &format!(
                            r#"
import sys
if not r"{path_str:}" in sys.path:
    sys.path.append(r"{path_str:}")
            "#
                        ),
                    );
                });
            }

            let py_app = read_python_source(&fullpath)?;
            // 他のプラグインは名前の無いモジュール ("") を共有していて、そこで読むと先に読んだプラグインの
            // Process なども属性に見えてしまう。コンポーネントのファイルは自分だけのモジュールで読む (issue #221)
            let module_name = format!(
                "juiz_component_{}",
                fullpath.file_stem().unwrap_or_default().to_string_lossy()
            );
            let module = module_from_code(py, &py_app, "", &module_name)?;
            match module.getattr(symbol_name) {
                Ok(manifest_bound) => {
                    Ok(pydict_to_value(
                        manifest_bound
                            .call0()?
                            .cast::<PyDict>()
                            .map_err(PyErr::from)?,
                    )?) // 関数コールしてPyDictを抽出してvalueに変換する
                }
                Err(_e) => {
                    let attrs = module.dir()?;
                    // println!("attrs: {attrs:?}");
                    if attrs.is_instance_of::<PyList>() {
                        let attr_list = attrs.cast::<PyList>().map_err(PyErr::from)?;
                        let attr_name_list = attr_list
                            .iter()
                            .map(|attr| Ok(attr.str()?.to_string()))
                            .filter(|s| s.is_ok() && !s.as_ref().unwrap().starts_with("_"))
                            .collect::<anyhow::Result<Vec<String>>>()
                            .unwrap();
                        let attrs = attr_name_list
                            .iter()
                            .map(|attr_name| {
                                Ok((
                                    attr_name.clone(),
                                    module.getattr(attr_name.as_str())?.unbind(),
                                ))
                            })
                            .collect::<anyhow::Result<Vec<(String, Py<PyAny>)>>>();
                        //println!("attrs: {attrs:?}");
                        let procs = attrs
                            .as_ref()
                            .unwrap()
                            .iter()
                            .filter(|(_attr_name, attr)| {
                                attr.to_string()
                                    .contains("juiz.decorators.JuizProcess object")
                            })
                            .collect::<Vec<&(String, Py<PyAny>)>>();
                        //println!("procs: {procs:?}");
                        let conts = attrs
                            .as_ref()
                            .unwrap()
                            .iter()
                            .filter(|(_attr_name, attr)| {
                                attr.to_string()
                                    .contains("juiz.decorators.JuizContainer object")
                            })
                            .collect::<Vec<&(String, Py<PyAny>)>>();
                        //println!("conts: {conts:?}");
                        let cont_procs = attrs
                            .as_ref()
                            .unwrap()
                            .iter()
                            .filter(|(_attr_name, attr)| {
                                attr.to_string()
                                    .contains("juiz.decorators.JuizContainerProcess object")
                            })
                            .collect::<Vec<&(String, Py<PyAny>)>>();
                        //println!("cont_procs: {cont_procs:?}");
                        let procs_vec = procs
                            .iter()
                            .map(|(_proc_name, proc_obj)| {
                                let manifest_function = proc_obj.getattr(py, "manifest")?;
                                let manifest_pyobj = manifest_function.call0(py)?;
                                pyany_to_value(manifest_pyobj.bind(py)).or_else(|e| Err(anyhow!(e)))
                            })
                            .collect::<anyhow::Result<Vec<Value>>>()?;
                        let mut conts_vec = conts
                            .iter()
                            .map(|(_cont_name, cont_obj)| {
                                let manifest_function = cont_obj.getattr(py, "manifest")?;
                                let manifest_pyobj = manifest_function.call0(py)?;
                                pyany_to_value(manifest_pyobj.bind(py)).or_else(|e| Err(anyhow!(e)))
                            })
                            .collect::<anyhow::Result<Vec<Value>>>()?;
                        let _cont_procs_vec = cont_procs
                            .iter()
                            .map(|(_cont_proc_name, cont_proc_obj)| {
                                let manifest_function = cont_proc_obj.getattr(py, "manifest")?;
                                let manifest_pyobj = manifest_function.call0(py)?;
                                let manif_value = pyany_to_value(manifest_pyobj.bind(py))
                                    .or_else(|e| Err(anyhow!(e)))?;
                                let container_type = manif_value
                                    .as_object()
                                    .unwrap()
                                    .get("container_type")
                                    .unwrap()
                                    .as_str()
                                    .unwrap()
                                    .to_owned();
                                for cont in conts_vec.iter_mut() {
                                    let cont_obj = cont.as_object_mut().unwrap();
                                    let cont_type_name = cont_obj
                                        .get("type_name")
                                        .unwrap()
                                        .as_str()
                                        .unwrap()
                                        .to_owned();
                                    if cont_type_name == container_type {
                                        let proc_obj = cont_obj
                                            .get_mut("processes")
                                            .unwrap()
                                            .as_array_mut()
                                            .unwrap();
                                        proc_obj.push(manif_value.clone());
                                    }
                                }
                                // println!("manif_value: {manif_value:}");
                                Ok(manif_value)
                            })
                            .collect::<anyhow::Result<Vec<Value>>>()?;
                        let type_name = fullpath.file_stem().unwrap().to_str().unwrap();
                        let manual_manifest_dic = serde_json::json!({
                            "type_name": type_name,
                            "description": "",
                            "language": "python",
                            "processes": procs_vec,
                            "containers": conts_vec,
                        });
                        //println!("manual_manifest: {manual_manifest_dic:}");
                        Ok(manual_manifest_dic)
                    } else {
                        Err(anyhow!(
                            "Pythonモジュール({fullpath:?})の属性一覧がリストではないため、コンポーネントのマニフェストを作れません。"
                        ))
                    }
                    //todo!("ここでcomponent_manifestを自動生成したい")
                }
            }
            //            let manifest_func: Py<PyAny> = module.getattr(symbol_name)?.into();
        }) {
            Ok(manifest) => Ok(manifest),
            Err(e) => {
                log::error!("get_manifest_with_name() failed. {e:}");
                Err(anyhow::Error::from(e))
            }
        }
    }

    pub fn load_process_factory(
        &self,
        working_dir: Option<PathBuf>,
        symbol_name: &str,
        type_name_opt: Option<&str>,
    ) -> JuizResult<ProcessFactoryPtr> {
        log::trace!("【呼出】PythonPlugin({:?})::load_process_factory(working_dir={working_dir:?}, symbol_name='{symbol_name}, type_name_opt={type_name_opt:?}')", self.path);
        self.init_path(working_dir.clone())?;
        // let type_name = self.path.file_stem().unwrap().to_str().unwrap();
        let type_name = match type_name_opt {
            Some(v) => v,
            None => {
                log::trace!(
                    "type_name_optが与えられませんでした。{:?}より類推します。",
                    self.path
                );
                self.path.file_stem().unwrap().to_str().unwrap()
            }
        };
        log::trace!("【load_process_factory】type_name = {type_name}");
        let fullpath = self.full_path(&working_dir);
        log::trace!("【load_process_factory】fullpath = {type_name}");
        let mut manifest = jvalue!({});
        let py_app = read_python_source(&fullpath)?;
        let pyfunc2 = Python::attach(|py| -> PyResult<Py<PyAny>> {
            let module = module_from_code(py, &py_app, fullpath.to_str().unwrap(), "")?;
            //let tuple = module.getattr(symbol_name)?.into_py(py).call0(py)?;
            // manifest = pyany_to_value(pytuple.get_item(0)?)?;
            let proc_object = module.getattr(type_name)?.unbind(); // .call0(py)?;
                                                                   //println!("tuple: {:?}", tuple.to_string());
                                                                   //let pytuple = tuple.extract::<&PyTuple>(py)?;
            let manifest_object = proc_object.getattr(py, "manifest")?.call0(py)?;
            manifest = pyany_to_value(manifest_object.bind(py))?;
            let pyfunc = proc_object;
            //Ok(tuple)
            Ok(pyfunc)
        })?;
        let signature = get_python_function_signature(&pyfunc2)?;
        log::trace!("Python関数の読み込みに成功。宣言： {manifest:}, シグネチャ： {signature}");
        let function = move |argument: CapsuleMap| -> JuizResult<Capsule> {
            Python::attach(|py| {
                python_process_call(
                    py,
                    &pyfunc2,
                    PyTuple::new(py, capsulemap_to_pytuple(py, &argument, &signature, 0)?)?,
                )
            })
            .or_else(|e| Err(anyhow!(e)))
        };
        // 言語はプラグインで決まる (Python の manifest() は language を書かないので既定の rust にならないように)
        let result_process_manifest =
            serde_json::from_value::<ProcessManifest>(crate::types::complete_type_schemas(manifest)).map(|m| m.language("python"));
        if result_process_manifest.is_err() {
            log::error!("【load_process_factory】【失敗】エラー({result_process_manifest:?})");
        }
        process_factory_create_from_trait(result_process_manifest?, function)
    }

    // pub fn load_container_factory_with_manifest(&self, working_dir: Option<PathBuf>, manifest: Value) -> JuizResult<ContainerFactoryPtr> {
    //     Ok(ContainerFactoryPtr::new(PythonContainerFactoryImpl::new(
    //         manifest,
    //         working_dir.unwrap_or(env!("CARGO_MANIFEST_DIR").into()).join(self.path.clone())
    //     )?))
    // }

    pub fn load_container_process_factory(
        &self,
        working_dir: Option<PathBuf>,
        symbol_name: &str,
        type_name_opt: Option<&str>,
    ) -> JuizResult<ContainerProcessFactoryPtr> {
        log::trace!("PythonPlugin({:?})::load_container_process_factory(symbol_name='{symbol_name}') called", self.path);
        self.init_path(working_dir.clone())?;
        let type_name = match type_name_opt {
            Some(v) => v,
            None => self.path.file_stem().unwrap().to_str().unwrap(),
        };
        // self.load_container_process_factory_with_manifest(working_dir.clone(), cp_profile.clone(), symbol_name)
        let fullpath = self.full_path(&working_dir);
        let mut manifest = jvalue!({});
        let py_app = read_python_source(&fullpath)?;
        let pyfunc2 = match Python::attach(|py| -> PyResult<Py<PyAny>> {
            log::debug!("Python::attach({py_app}) for load_Container_process_factory({symbol_name}, {type_name_opt:?}), fullpath={fullpath:?}");
            let module = module_from_code(py, &py_app, fullpath.to_str().unwrap(), "")?;
            let proc_object = module.getattr(type_name)?.unbind();
            let manifest_object = proc_object.getattr(py, "manifest")?.call0(py)?;
            manifest = pyany_to_value(manifest_object.bind(py))?;
            let pyfunc = proc_object;

            Ok(pyfunc)
        }) {
            Ok(v) => Ok(v),
            Err(e) => {
                Python::attach(|py| {
                    log::error!("Python::attach() failed. Error({e:?})");
                    if let Some(tb) = e.traceback(py) {
                        log::error!("Traceback: {}", tb);
                    }
                });
                Err(e)
            }
        }?;

        let signature = get_python_function_signature(&pyfunc2)?;
        let function = move |container: &ContainerImpl<PythonContainerStruct>,
                             argument: CapsuleMap|
              -> JuizResult<Capsule> {
            // println!("container process impl called: {argument:?}");
            Python::attach(|py| {
                let start_index = 1;
                let v = capsulemap_to_pytuple(py, &argument, &signature, start_index)?;
                let elements = arg_to_pyargs(container, &v);
                let return_value = python_process_call(py, &pyfunc2, PyTuple::new(py, elements)?);
                // println!("return_value : {return_value:?}");
                return_value
            })
            .or_else(|e| Err(anyhow!(e)))
        };

        let manifest: ProcessManifest = serde_json::from_value::<ProcessManifest>(crate::types::complete_type_schemas(manifest))?.language("python");
        // readonly (transformations.md §14、#377) なら Container を読み出しロックで呼ぶ。
        // Python のオブジェクトの書き換えは止められないので、利用者の状態を書き換えないのは書き手が守る
        let binded = if manifest.readonly {
            bind_container_function_readonly(function)
        } else {
            bind_container_function(move |c: &mut ContainerImpl<PythonContainerStruct>, a| function(c, a))
        };
        container_process_factory_create_from_trait(manifest, binded)
        .or_else(|e| {
            log::error!("container_process_factory_create_from_trait() failed.");
            Err(e)
        })
    }

    // fn load_container_process_factory_with_manifest(&self, working_dir: Option<PathBuf>, manifest: Value, symbol_name: &str) -> JuizResult<ContainerProcessFactoryPtr> {
    //     Ok(ContainerProcessFactoryPtr::new(PythonContainerProcessFactoryImpl::new(
    //         manifest,
    //         working_dir.unwrap_or(env!("CARGO_MANIFEST_DIR").into()).join(self.path.clone()),
    //         symbol_name
    //     )?))
    // }

    pub fn load_container_factory(
        &self,
        working_dir: Option<PathBuf>,
        symbol_name: &str,
        type_name_opt: Option<&str>,
    ) -> JuizResult<ContainerFactoryPtr> {
        log::trace!("【呼出】PythonPlugin({:?})::load_container_factory(symbol_name='{symbol_name}') called", self.path);
        // Container の Factory だけを読むときも pythonpath を足す (先に ContainerProcess を読んでいなくても import juiz できるように)
        self.init_path(working_dir.clone())?;

        let type_name = match type_name_opt {
            Some(v) => v,
            None => self.path.file_stem().unwrap().to_str().unwrap(),
        };
        //let type_name = ;
        let fullpath = self.full_path(&working_dir);
        let mut manifest = jvalue!({});
        let py_app = read_python_source(&fullpath)?;
        let pyfunc2 = Python::attach(|py| -> PyResult<Py<PyAny>> {
            let module = module_from_code(py, &py_app, fullpath.to_str().unwrap(), "")?;
            //let tuple = module.getattr(symbol_name)?.into_py(py).call0(py)?;
            //let pytuple = tuple.extract::<&PyTuple>(py)?;
            //manifest = pyany_to_value(pytuple.get_item(0)?)?;
            //let pyfunc = pytuple.get_item(1)?.extract::<&PyFunction>()?;

            //let tuple = module.getattr(symbol_name)?.into_py(py).call0(py)?;

            let proc_object = module.getattr(type_name)?.unbind(); // .call0(py)?;
                                                                   // println!("loaded proc_object: {proc_object:?}");
                                                                   //println!("tuple: {:?}", tuple.to_string());
                                                                   //let pytuple = tuple.extract::<&PyTuple>(py)?;
            let manifest_object = proc_object.getattr(py, "manifest")?.call0(py)?;
            manifest = pyany_to_value(manifest_object.bind(py))?;
            let pyfunc = proc_object;

            Ok(pyfunc)
        })?;
        let signature = get_python_function_signature(&pyfunc2)?;
        let constructor =
            move |cm: ContainerManifest, argument: CapsuleMap| -> JuizResult<ContainerPtr> {
                let pyobj = Python::attach(|py| {
                    //    let v: Value = arg.into();
                    let start_index = 0;
                    let v = capsulemap_to_pytuple(py, &argument, &signature, start_index).unwrap();
                    //let elements = arg_to_pyargs(container, &v);
                    //let return_value = python_process_call(py, &pyfunc2, PyTuple::new_bound(py, v));
                    //return_value
                    pyfunc2.call1(py, PyTuple::new(py, v)?)
                })?;
                let container = ContainerImpl::new(cm, Box::new(PythonContainerStruct { pyobj }))?;
                // ContainerProcess の第 1 引数 (利用者のオブジェクト) から ContainerPose にたどれるようにする (#371)
                Python::attach(|py| {
                    super::pose::attach_pose_handle(py, &container.t.pyobj, container.pose_handle())
                });
                Ok(ContainerPtr::new(container))
            };

        container_factory_create(
            serde_json::from_value::<ContainerManifest>(crate::types::complete_type_schemas(manifest))?.language("python"),
            Arc::new(constructor),
        )
    }

    pub fn load_component_manifest(
        &self,
        working_dir: Option<PathBuf>,
    ) -> JuizResult<ComponentManifest> {
        log::trace!("【呼出】load_component_manifest()");
        match self.get_component_manifest_with_name(working_dir, "component_manifest") {
            Ok(manif) => serde_json::from_value(crate::types::complete_component_type_schemas(manif))
                .or_else(|e| Err(anyhow!(e))),
            Err(e) => {
                log::error!("【PythonPlugin::load_component_manifest】Pythonコンポーネント({:?})の読み込みに失敗しました。{e:}", self.path);
                Err(anyhow!(
                    "Pythonコンポーネント({:?})の読み込みに失敗しました。{e:}",
                    self.path
                ))
            }
        }
    }
}

/// プラグインの Python コードをモジュールとして読み込む。
/// import に失敗した (ModuleNotFoundError) ときは、必要な準備を案内するメッセージを付けて返す。
/// Python ファイルを読み込む。失敗したときはパスをエラーに含める。
fn read_python_source(path: &Path) -> std::io::Result<String> {
    fs::read_to_string(path).map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!("Pythonファイル({path:?})を読み込めませんでした: {e}"),
        )
    })
}

fn module_from_code<'py>(
    py: Python<'py>,
    code: &str,
    file_name: &str,
    module_name: &str,
) -> PyResult<Bound<'py, PyModule>> {
    // Python のモジュールは必ずここを通るので、最初の 1 回で venv の site-packages を足しておく (#296)
    super::venv::add_virtualenv_once(py);
    let code = to_cstring(code)?;
    let file_name = to_cstring(file_name)?;
    let module_name = to_cstring(module_name)?;
    PyModule::from_code(py, &code, &file_name, &module_name).map_err(|e| {
        if !e.is_instance_of::<PyModuleNotFoundError>(py) {
            return e;
        }
        let hinted = PyModuleNotFoundError::new_err(format!(
            "{}. Python plugins need pyjuiz (the `juiz` module) and its dependencies: \
             run `python3 -m pip install pyyaml httpx pillow` and add \
             bindings/pyjuiz to PYTHONPATH (or `python3 -m pip install pyjuiz`). \
             For juiz's own tests, `scripts/test.sh` checks these.",
            e.value(py)
        ));
        hinted.set_cause(py, Some(e));
        hinted
    })
}

/// sys.path の追加など、結果のモジュールを使わない Python コードを実行する
fn run_python_code<'py>(py: Python<'py>, code: &str) -> PyResult<Bound<'py, PyModule>> {
    module_from_code(py, code, "", "")
}

/// PyModule::from_code に渡す C 文字列にする。途中に NUL があれば ValueError
fn to_cstring(s: &str) -> PyResult<CString> {
    CString::new(s).map_err(|e| {
        PyValueError::new_err(format!("Python のコードに NUL 文字が含まれています: {e}"))
    })
}

fn arg_to_pyargs<'a>(
    c: &'a ContainerImpl<PythonContainerStruct>,
    arg: &'a Vec<Py<PyAny>>,
) -> Vec<&'a Py<PyAny>> {
    let mut vec_arg: Vec<&Py<PyAny>> = Vec::new();
    vec_arg.push(&c.t.pyobj);
    vec_arg.extend(arg.iter());
    vec_arg
}

pub fn get_python_function_signature(func: &Py<PyAny>) -> PyResult<Value> {
    Python::attach(|py| {
        let py_app = r#"
from inspect import signature
def argument_info(func):
    sig = signature(func)
    sig_dict = []
    for k, v in sig.parameters.items():
        sig_dict.append( {
            "key": k,
            "kind": str(v.kind),
            "name": v.name,
            "annotation": str(getattr(v.annotation, "__name__", v.annotation)) if v.annotation is not v.empty else "empty",
            "default": str(v.default) if v.default is not v.empty else "empty",
        } )
    return sig_dict
        "#;
        let module = module_from_code(py, py_app, "", "")?;
        let value = module.getattr("argument_info")?.call1((func.bind(py),))?;
        pyany_to_value(&value)
    })
}

// pub fn get_entry_point(fullpath: &PathBuf, symbol_name: &str) -> PyResult<Py<PyAny>> {
//     Python::attach(|py| -> PyResult<Py<PyAny>> {
//         let py_app = fs::read_to_string(fullpath).unwrap();
//         let module = PyModule::from_code_bound(py, &py_app.to_string(), fullpath.to_str().unwrap(), "")?;
//         module.getattr(symbol_name)?.into_py(py).call0(py)
//     })
// }

pub fn check_object_is_ndarray(_py: &Python, value: &Bound<PyAny>) -> bool {
    value.get_type().to_string() == "<class 'numpy.ndarray'>".to_owned()
}

fn function_argument_name_list(signature: &Value) -> JuizResult<Vec<String>> {
    Ok(get_array(signature)?
        .iter()
        .map(|v| obj_get_str(v, "name").unwrap().to_owned())
        .collect::<Vec<String>>())
}

pub fn capsulemap_to_pytuple<'a>(
    py: Python,
    value: &'a CapsuleMap,
    signature: &Value,
    start_index: usize,
) -> JuizResult<Vec<Py<PyAny>>> {
    let arg_name_list = function_argument_name_list(signature)?;
    let mut index = start_index;
    let mut vec: Vec<Py<PyAny>> = Vec::new();
    for (i, arg_name) in arg_name_list.iter().enumerate() {
        if i < index {
            continue;
        };
        let v = value.get(arg_name.as_str())?;
        vec.push(capsuleptr_to_pyany(py, &v));
        index += 1;
    }
    return Ok(vec);
    // value.iter().map(|(_k, v)| {
    //     let arg_name = arg_name_list.get(index);
    //     capsuleptr_to_pyany(py, v)

    // } ).collect::<Vec<Py<PyAny>>>()
}
#[allow(unused)]
pub fn value_to_pytuple<'a>(py: Python, value: &'a Value) -> Vec<Py<PyAny>> {
    vec![value_to_pyany(py, value)]
}

fn valuearray_to_pyany(py: Python, arr: &Vec<Value>) -> Py<PyAny> {
    arr.iter()
        .map(|v| value_to_pyany(py, v))
        .collect::<Vec<Py<PyAny>>>()
        .into_py_any(py)
        .unwrap()
}

fn valueobj_to_pyany(py: Python, map: &Map<String, Value>) -> Py<PyAny> {
    map.iter()
        .map(|(k, v)| (k.clone(), value_to_pyany(py, v)))
        .collect::<HashMap<String, Py<PyAny>>>()
        .into_py_any(py)
        .unwrap()
}

pub(super) fn value_to_pyany(py: Python, value: &Value) -> Py<PyAny> {
    if value.is_i64() {
        return (value.as_i64().unwrap()).into_py_any(py).unwrap();
    } else if value.is_f64() {
        return (value.as_f64().unwrap()).into_py_any(py).unwrap();
    } else if value.is_boolean() {
        return (value.as_bool().unwrap()).into_py_any(py).unwrap();
    } else if value.is_string() {
        return (value.as_str().unwrap()).into_py_any(py).unwrap();
    } else if value.is_null() {
        return py.None();
    } else if value.is_u64() {
        return (value.as_u64().unwrap()).into_py_any(py).unwrap();
    } else if value.is_array() {
        return valuearray_to_pyany(py, value.as_array().unwrap());
    } else if value.is_object() {
        return valueobj_to_pyany(py, value.as_object().unwrap());
    }
    todo!()
}

fn capsuleptr_to_pyany(py: Python, value: &CapsulePtr) -> Py<PyAny> {
    // Python が作ったネイティブ値なら、変換せずにそのまま渡す (lazy-evaluation.md §7)
    if let Ok(Some(cell)) = value.native_cell() {
        if let Some(native) = cell.value().as_any().downcast_ref::<PythonNative>() {
            return native.object.clone_ref(py);
        }
    }
    if value.is_value().unwrap() {
        return value.lock_as_value(|v| value_to_pyany(py, v)).unwrap();
    } else if value.is_image().unwrap() {
        return value.lock_as_image(|img| image_to_pyany(py, img)).unwrap();
    }
    todo!("capsuleptr_to_pyany failed. CapsulePtr type is not available yet. Value is {value:?}")
}

/// PIL との画像の受け渡しに使う Python の関数。1 度だけコンパイルする
const PIL_CONVERTER_CODE: &str = r"
from PIL import Image

def image_from_buffer(mode, w, h, data):
    return Image.frombytes(mode, (w, h), data)

# PIL のモードのうち、そのままのバイト列で juiz の画像にできるもの
RAW_MODES = ('L', 'LA', 'RGB', 'RGBA', 'I;16')

def image_to_raw(img):
    if img.mode not in RAW_MODES:
        return None
    return (img.mode, img.width, img.height, img.tobytes())
";

fn pil_converter<'py>(py: Python<'py>, name: &str) -> PyResult<Bound<'py, PyAny>> {
    static MODULE: pyo3::sync::PyOnceLock<Py<PyModule>> = pyo3::sync::PyOnceLock::new();
    let module = MODULE.get_or_try_init(py, || {
        module_from_code(py, PIL_CONVERTER_CODE, "juiz_pil_converter.py", "juiz_pil_converter")
            .map(|m| m.unbind())
    })?;
    module.bind(py).getattr(name)
}

/// 画像を PIL の画像にする。PIL にそのまま渡せる形式 (L, LA, RGB, RGBA, I;16) はそのバイト列を、
/// それ以外 (16 ビットの RGB など、浮動小数点) は 8 ビットの RGB / RGBA にしてから渡す
fn image_to_pyany(py: Python, image: &DynamicImage) -> Py<PyAny> {
    image_to_pil(py, image).unwrap_or_else(|e| {
        panic!("can not convert an image ({:?}) to PIL. {e}", image.color())
    })
}

/// PyMemoryView_FromMemory の読み取り専用の印。pyo3::ffi::PyBUF_READ は abi3-py310 (pip の juiz-cli) では
/// 定義されないので、CPython の値 (Include/pybuffer.h) をここに書く
const PYBUF_READ: std::os::raw::c_int = 0x100;

fn image_to_pil(py: Python, image: &DynamicImage) -> PyResult<Py<PyAny>> {
    use image::DynamicImage::*;
    let converted;
    let (mode, image) = match image {
        ImageLuma8(_) => ("L", image),
        ImageLumaA8(_) => ("LA", image),
        ImageRgb8(_) => ("RGB", image),
        ImageRgba8(_) => ("RGBA", image),
        // I;16 は 16 ビットのリトルエンディアン。as_bytes はネイティブの並びなので、ビッグエンディアンでは下の RGB にする
        ImageLuma16(_) if cfg!(target_endian = "little") => ("I;16", image),
        ImageLumaA16(_) => {
            converted = DynamicImage::ImageLumaA8(image.to_luma_alpha8());
            ("LA", &converted)
        }
        _ if image.color().has_alpha() => {
            converted = DynamicImage::ImageRgba8(image.to_rgba8());
            ("RGBA", &converted)
        }
        _ => {
            converted = DynamicImage::ImageRgb8(image.to_rgb8());
            ("RGB", &converted)
        }
    };
    let bytes = image.as_bytes();
    // 画素のバイト列を複製せずに見せる。frombytes は PIL の中に写すだけで参照を残さないが、
    // 念のため呼んだ後に release して、この関数の外から触れないようにする
    // SAFETY: bytes はこの関数の間は生きていて、読み取り専用の memoryview は書き込まない
    let view = unsafe {
        let ptr = pyo3::ffi::PyMemoryView_FromMemory(
            bytes.as_ptr() as *mut std::os::raw::c_char,
            bytes.len() as pyo3::ffi::Py_ssize_t,
            PYBUF_READ,
        );
        Bound::from_owned_ptr_or_err(py, ptr)?
    };
    let result = pil_converter(py, "image_from_buffer")?.call1((
        mode,
        image.width(),
        image.height(),
        &view,
    ));
    view.call_method0("release")?;
    Ok(result?.unbind())
}

// pub fn python_process_call(py: Python, entry_point: &Py<PyAny>, arguments: Vec<Py<PyAny>>) -> JuizResult<Capsule> {
//     match entry_point.call1(py, PyTuple::new_bound(py, arguments)) {
//         Ok(result) => {
//             Ok(pyany_to_value(result.extract::<&PyAny>(py)?)?.into())
//         }
//         Err(e) => {
//             log::error!("Error calling python call. {e:}");
//             Err(anyhow::Error::from(e))
//         }
//     }
// }

// #[cfg(feature="opencv4")]
// pub fn python_process_call(py: Python, entry_point: &Py<PyAny>, pytuple: pyo3::Bound<PyTuple>) -> JuizResult<Capsule> {
//     match entry_point.call1(py, pytuple) {
//         Ok(v) => {
//             let object = v.extract::<&PyAny>(py)?;
//             Ok(if check_object_is_ndarray(&py, object) {
//                 pyany_to_mat(py, object).unwrap()
//             } else {
//                 pyany_to_value(object)?.into()
//             })
//         },
//         Err(e) => {
//             let trace_str = e.traceback(py).and_then(|trace| { Some(format!("{:}", trace.format().unwrap())) }).or(Some("".to_owned())).unwrap();
//             log::error!("Error in Python::attach for ContainerProcess.call(). Error({e:}). Traceback: {trace_str:}");
//             Err(anyhow!(e))
//         },
//     }

// }

// #[cfg(not(feature="opencv4"))]
pub fn python_process_call(
    py: Python,
    entry_point: &Py<PyAny>,
    pytuple: pyo3::Bound<PyTuple>,
) -> JuizResult<Capsule> {
    log::trace!("【呼出】python_process_call()");
    // 呼ぶ間だけ juiz の Process の span を opentelemetry-python の文脈にする (docs/spec/telemetry.md §6.7、#718)
    match super::telemetry::with_trace_context(py, || entry_point.call1(py, pytuple)) {
        Ok(v) => Ok(pyany_to_capsule(v.bind(py))?),
        Err(e) => {
            let trace_str = e
                .traceback(py)
                .and_then(|trace| Some(format!("{:}", trace.format().unwrap())))
                .or(Some("".to_owned()))
                .unwrap();
            log::error!("Error in Python::attach for ContainerProcess.call(). Error({e:}). Traceback: {trace_str:}");
            Err(anyhow!(e))
        }
    }
}

// #[cfg(feature="opencv4")]
// fn pytuple_to_mat(pytuple: &PyTuple) -> JuizResult<Capsule> {
//     let shape = pytuple.get_item(0)?.extract::<&PyTuple>()?.into_iter().map(|v|{v.extract::<i32>().unwrap()}).collect::<Vec<i32>>();
//     Ok(opencv::core::Mat::new_rows_cols_with_data(
//         shape[0] * shape[2],
//         shape[1],
//         pytuple.get_item(1)?.extract::<&PyBytes>()?.as_bytes()
//     )?.reshape(3, shape[0])?.try_clone()?.into())
// }

// // #[cfg(feature="opencv4")]
// pub fn pyany_to_mat(py: Python, object: &PyAny) -> JuizResult<Capsule> {
//     let py_app = r#"
// import cv2
// def to_tuple(mat):
//     return (mat.shape, mat.data.tobytes())
//     "#;
//     let symbol_name = "to_tuple";
//     let module = PyModule::from_code_bound(py, &py_app, "", "").or_else(|e| { Err(anyhow!(e))})?;
//     let func: Py<PyAny> = module.getattr(symbol_name)?.into();
//     let result = func.call1(py, PyTuple::new_bound(py,[object]))?;
//     //log::error!("pyany_to_mat, resultis {result:?}/{:}", result.to_string());
//     pytuple_to_mat(result.extract::<&PyTuple>(py)?)
// }

pub fn pyany_to_value(value: &Bound<PyAny>) -> PyResult<Value> {
    if value.is_instance_of::<PyBool>() {
        Ok(Value::from(value.extract::<bool>()?))
    } else if value.is_instance_of::<PyString>() {
        Ok(Value::from(value.extract::<String>()?))
    } else if value.is_instance_of::<PyFloat>() {
        // NaN・無限大は "NaN"・"Infinity"・"-Infinity" にする (datatype.md §4)
        Ok(juiz_sdk::types::float_to_value(value.extract::<f64>()?))
    } else if value.is_instance_of::<PyInt>() {
        pyint_to_value(value)
    } else if value.is_instance_of::<PyList>() {
        pylist_to_value(value.cast::<PyList>()?)
    } else if value.is_instance_of::<PyTuple>() {
        pytuple_to_value(value.cast::<PyTuple>()?)
    } else if value.is_instance_of::<PySet>() {
        pyset_to_value(value.cast::<PySet>()?)
    } else if value.is_instance_of::<PyDict>() {
        pydict_to_value(value.cast::<PyDict>()?)
    } else if value.is_instance_of::<PyNone>() {
        Ok(Value::Null)
    } else if is_juiz_typed(value) {
        // juiz-idl が生成した型 (dataclass・enum.Enum) は to_value() で辞書の表し方にする (datatype.md §20)
        pyany_to_value(&value.call_method0("to_value")?)
    } else if value.hasattr("tolist")? {
        // numpy の配列とスカラーは tolist() で Python の値にしてから変換する (lazy-evaluation.md §11)
        pyany_to_value(&value.call_method0("tolist")?)
    } else {
        let pytype = value.get_type();
        log::error!("Error for pyany_to_value. Error({pytype:?} is not available)");
        Err(PyTypeError::new_err(format!(
            "PythonのProcessの値としてjuizが対応していないタイプ({})が渡されました。",
            python_type_name(value)
        )))
    }
}

/// Python の Process の戻り値を Capsule に包む。
///
/// str・int・float・bool・None は今のまま Value にし、それ以外 (dict、list、numpy の配列、
/// PIL の画像など) は変換せずに Native(python) で包む (lazy-evaluation.md §4)。
pub fn pyany_to_capsule(value: &Bound<PyAny>) -> PyResult<Capsule> {
    if value.is_instance_of::<PyBool>() {
        Ok(Value::from(value.extract::<bool>()?).into())
    } else if value.is_instance_of::<PyString>() {
        Ok(Value::from(value.extract::<String>()?).into())
    } else if value.is_instance_of::<PyFloat>() {
        Ok(juiz_sdk::types::float_to_value(value.extract::<f64>()?).into())
    } else if value.is_instance_of::<PyInt>() {
        Ok(pyint_to_value(value)?.into())
    } else if value.is_instance_of::<PyNone>() {
        Ok(Value::Null.into())
    } else {
        Ok(Capsule::from_native(PythonNative::new(value)))
    }
}

/// Python のオブジェクトを包んだネイティブ値 (lazy-evaluation.md §3、§4)
#[derive(Debug)]
pub struct PythonNative {
    pub object: Py<PyAny>,
    kind: NativeKind,
    type_name: String,
}

impl PythonNative {
    /// GIL を持っている間に作る。kind と型名はここで決める
    pub fn new(value: &Bound<PyAny>) -> Self {
        let kind = if is_pil_image(value) {
            NativeKind::Image
        } else {
            NativeKind::Value
        };
        Self {
            object: value.clone().unbind(),
            kind,
            type_name: python_type_name(value),
        }
    }
}

impl NativeValue for PythonNative {
    fn language(&self) -> &str {
        "python"
    }

    fn kind(&self) -> NativeKind {
        self.kind
    }

    fn type_name(&self) -> String {
        self.type_name.clone()
    }

    fn encode(&self) -> JuizResult<EncodedValue> {
        log::trace!("PythonNative({}).encode() called", self.type_name);
        Python::attach(|py| -> PyResult<EncodedValue> {
            let object = self.object.bind(py);
            Ok(match self.kind {
                NativeKind::Image => EncodedValue::Image(pil_to_image(py, object)?),
                NativeKind::Value => EncodedValue::Value(pyany_to_value(object)?),
            })
        })
        .or_else(|e| Err(anyhow!(e)))
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }
}

/// 表示用の型名。組み込み型は "dict"、それ以外は "numpy.ndarray" のようにモジュール名を付ける
fn python_type_name(value: &Bound<PyAny>) -> String {
    let pytype = value.get_type();
    let qualname = pytype
        .getattr("__qualname__")
        .and_then(|v| v.extract::<String>())
        .unwrap_or_else(|_| "unknown".to_owned());
    match pytype
        .getattr("__module__")
        .and_then(|v| v.extract::<String>())
    {
        Ok(module) if module != "builtins" && !module.is_empty() => format!("{module}.{qualname}"),
        _ => qualname,
    }
}

/// juiz-idl が生成した型 (pyjuiz の juiz.datatype が型参照 `__juiz_type__` を付けたクラス) の値か
fn is_juiz_typed(value: &Bound<PyAny>) -> bool {
    value.get_type().hasattr("__juiz_type__").unwrap_or(false)
        && value.hasattr("to_value").unwrap_or(false)
}

fn is_pil_image(value: &Bound<PyAny>) -> bool {
    // PIL.Image.Image の派生 (PngImageFile など) も画像として扱う
    match value
        .get_type()
        .getattr("__mro__")
        .and_then(|m| Ok(m.cast_into::<PyTuple>()?))
    {
        Ok(mro) => mro
            .iter()
            .any(|t| t.to_string() == "<class 'PIL.Image.Image'>"),
        Err(_) => false,
    }
}

fn pil_to_image(py: Python, value: &Bound<PyAny>) -> PyResult<DynamicImage> {
    if let Some(image) = pil_raw_to_image(py, value)? {
        return Ok(image);
    }
    // そのままのバイト列で受け取れないモード (P、1、F など) は PNG を通す
    let app_code = r"
import io

def convert_img(img):
    output = io.BytesIO()
    img.save(output, format='PNG')
    return output.getvalue() # Hex Data
";
    let module = module_from_code(py, app_code, "", "")?;
    let output = module.getattr("convert_img")?.call1((value,))?;
    let byte_output = output.cast::<PyBytes>()?;
    image::load_from_memory_with_format(byte_output.as_bytes(), ImageFormat::Png).or_else(|e| {
        log::error!("Image load from memmory error. Error: {e:?}");
        Err(PyValueError::new_err(format!(
            "Image load from memory error. Error: {e:?}"
        )))
    })
}

/// PIL の画像を、PNG を通さずにバイト列で受け取る。対応していないモードなら None
fn pil_raw_to_image(py: Python, value: &Bound<PyAny>) -> PyResult<Option<DynamicImage>> {
    let raw = pil_converter(py, "image_to_raw")?.call1((value,))?;
    if raw.is_none() {
        return Ok(None);
    }
    let (mode, w, h, data): (String, u32, u32, Bound<PyBytes>) = raw.extract()?;
    let bytes = data.as_bytes();
    let size_error = || PyValueError::new_err(format!("PIL image data does not match its size ({w}x{h} {mode})"));
    let image = match mode.as_str() {
        "L" => DynamicImage::ImageLuma8(image::ImageBuffer::from_raw(w, h, bytes.to_vec()).ok_or_else(size_error)?),
        "LA" => DynamicImage::ImageLumaA8(image::ImageBuffer::from_raw(w, h, bytes.to_vec()).ok_or_else(size_error)?),
        "RGB" => DynamicImage::ImageRgb8(image::ImageBuffer::from_raw(w, h, bytes.to_vec()).ok_or_else(size_error)?),
        "RGBA" => DynamicImage::ImageRgba8(image::ImageBuffer::from_raw(w, h, bytes.to_vec()).ok_or_else(size_error)?),
        "I;16" => {
            let v: Vec<u16> = bytes
                .chunks_exact(2)
                .map(|b| u16::from_le_bytes([b[0], b[1]]))
                .collect();
            DynamicImage::ImageLuma16(image::ImageBuffer::from_raw(w, h, v).ok_or_else(size_error)?)
        }
        _ => return Ok(None),
    };
    Ok(Some(image))
}

fn pylist_to_value(pylist: &Bound<PyList>) -> PyResult<Value> {
    let mut vec: Vec<Value> = Vec::new();
    for value in pylist.iter() {
        vec.push(pyany_to_value(&value)?);
    }
    Ok(vec.into())
}
/// i64 に入らない正の整数は u64 として読む (juiz から渡した u64 をそのまま返せるように)
fn pyint_to_value(value: &Bound<PyAny>) -> PyResult<Value> {
    match value.extract::<i64>() {
        Ok(v) => Ok(Value::from(v)),
        Err(_) => Ok(Value::from(value.extract::<u64>()?)),
    }
}

fn pytuple_to_value(pytuple: &Bound<PyTuple>) -> PyResult<Value> {
    let mut vec: Vec<Value> = Vec::new();
    for value in pytuple.iter() {
        vec.push(pyany_to_value(&value)?);
    }
    Ok(vec.into())
}
fn pyset_to_value(pyset: &Bound<PySet>) -> PyResult<Value> {
    let mut vec: Vec<Value> = Vec::new();
    for value in pyset.iter() {
        vec.push(pyany_to_value(&value)?);
    }
    Ok(vec.into())
}

pub fn pydict_to_value(pydict: &Bound<PyDict>) -> PyResult<Value> {
    let mut map: HashMap<String, Value> = HashMap::new();
    for (key, value) in pydict.iter() {
        map.insert(key.extract::<String>()?, pyany_to_value(&value)?);
    }
    Ok(jvalue!(map))
}
