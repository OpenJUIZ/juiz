import base64
import re
import threading
import urllib.parse
import warnings
import httpx
import json, io
from PIL import Image
from io import BytesIO
from ..datatype import to_value as _to_value
from . import ipc as _ipc
from .ipc import IpcError, DEFAULT_IPC_NAME, ipc_address


class UnsupportedMediaTypeError(Exception): pass
class BadRequestError(Exception): pass
class ForbiddenError(Exception): pass
class NotFoundError(Exception): pass
class RequestTimeoutError(Exception): pass
class InternalServerError(Exception): pass
class AmbiguousNameError(Exception): pass


error_code_and_ex={
    415: UnsupportedMediaTypeError,
    400: BadRequestError,
    403: ForbiddenError,
    404: NotFoundError,
    408: RequestTimeoutError,
    500: InternalServerError,
}

# 古い名前 profile_full() を使ったときの DeprecationWarning は、名前ごとに初めの 1 回だけ出す
# (docs/spec/manifest-profile.md §7 の 1)
_warned_deprecated_names = set()


def _warn_deprecated(old_name, new_name):
    if old_name not in _warned_deprecated_names:
        _warned_deprecated_names.add(old_name)
        warnings.warn(f"{old_name} is deprecated; use {new_name}", DeprecationWarning, stacklevel=3)


def _is_function_not_found(e):
    """相手のブローカーにその関数が無いというエラーか。新しい juiz は 404、古い juiz は 500 と同じエラーの文を返す"""
    return isinstance(e, NotFoundError) or 'CRUDBroker can not detect function (' in str(e)


class CRUDProxy():
    
    def __init__(self):
        pass

    def read_profile(self, class_name, param_dict={}):
        """<class_name>/profile を読む。相手が古い juiz で profile が無ければ profile_full を呼び直す
        (docs/spec/manifest-profile.md §7 の 4)。古いと分かった相手には、以後はじめから profile_full を呼ぶ"""
        if not getattr(self, '_legacy_profile', False):
            try:
                return self.read(class_name, 'profile', param_dict)
            except Exception as e:
                if not _is_function_not_found(e):
                    raise
                self._legacy_profile = True
        return self.read(class_name, 'profile_full', param_dict)
    
    def _url(self, class_name, function_name, param_dict: dict=None):
        if param_dict is None:
            return f'/api/{class_name}/{function_name}'
        else:
            # 値は URL に使えない文字 (Transform の ID の '|' など) を符号化する (issue #370)
            return f'/api/{class_name}/{function_name}?' + '&'.join(
                [f'{k}={urllib.parse.quote(str(v), safe="")}' for k, v in param_dict.items()])
    
    def read(self, class_name, function_name, param_dict={}):
        pass
    
    def delete(self, class_name, function_name, param_dict={}):
        pass
    
    def create(self, class_name, function_name, body, param_dict={}):
        pass
    
    def update(self, class_name, function_name, body, param_dict={}):
        pass

    def read_model(self, identifier):
        """Container のモデルの中身 (bytes)。JSON の経路 {info, data: base64} (docs/spec/container-model.md §6.3)"""
        v = self.read('container', 'model', {'identifier': identifier})
        return base64.b64decode(v['data'])

    def is_self_broker(self, broker_type, broker_name):
        """ID のブローカー部分 (<broker_type>://<broker_name>) が、この接続先の System を指すか (issue #502)"""
        return False
    
class HttpProxy(CRUDProxy):
    
    def __init__(self, host, port):
        self._host = host
        self._port = port
        self._base_url = 'http://' + self._host + ':' + str(self._port)
        pass

    def broker_id(self):
        """別 System に渡す ID のブローカーの部分 ('http://host:port')"""
        return self._base_url

    def is_self_broker(self, broker_type, broker_name):
        """http://<host>:<port> がこの接続先を指すか (issue #502)。ポートが同じで、ホストが
        接続に使ったホストかループバック (localhost・127.0.0.1・::1) なら同じとみなす"""
        if broker_type != 'http':
            return False
        host, port = _split_host_port(broker_name)
        if port is None or str(port) != str(self._port):
            return False
        return host == self._host or host in _LOOPBACK_HOSTS

    def _do_response(self, response):
        if response.status_code == 200:
            ct = response.headers.get('content-type', None)
            if ct and ct == 'application/json':
                return response.json()
            elif ct and ct == 'image/png':
                return Image.open(BytesIO(response.content)).convert('RGB')
        else:
            # サーバーのエラーメッセージ ({"message": ...}) を例外に載せる (issue #171)
            try:
                message = response.json().get('message', response.text)
            except Exception:
                message = response.text
            raise error_code_and_ex.get(response.status_code, InternalServerError)(message)
    
    def read(self, class_name, function_name, param_dict={}):
        url = self._url(class_name, function_name, param_dict)
        return self._get(url)
    
    def delete(self, class_name, function_name, param_dict={}):
        url = self._url(class_name, function_name, param_dict)
        return self._delete(url)
    
    def create(self, class_name, function_name, body: dict, param_dict: dict={}):
        url = self._url(class_name, function_name, param_dict)
        return self._post(url, body)
    
    def update(self, class_name, function_name, body, param_dict={}, profile=None):
        url = self._url(class_name, function_name, param_dict)
        return self._patch(url, body, profile=profile)
    
    def read_model(self, identifier):
        """Container のモデルの中身 (bytes)。HTTP は生のバイト列で返す (docs/spec/container-model.md §6.2)"""
        url = self._url('container', 'model', {'identifier': identifier})
        with httpx.Client() as client:
            response = client.get(self._base_url + url)
        if response.status_code != 200:
            self._do_response(response)  # エラーの本文を例外に載せる
        return response.content

    def _get(self, url):
        with httpx.Client() as client:
            return self._do_response(client.get(self._base_url + url))                
        return None

    def _delete(self, url):
        with httpx.Client() as client:
            return self._do_response(client.delete(self._base_url + url))                
        return None

    def _post(self, url, data):
        with httpx.Client() as client:
            return self._do_response(client.post(self._base_url + url,
                                    data=json.dumps(data),
                                   headers={"Content-Type": "application/json"}
                                   ))
        return None

    def _patch(self, url, data, profile=None):
        with httpx.Client() as client:
            img_key_value = None
            serializable_data = {}
            if isinstance(data, Image.Image):
                #print('prof:', profile)
                pass
            else:
                for k, v in data.items():
                    if isinstance(v, Image.Image):
                        img_key_value = (k, v)
                    else:
                        serializable_data[k] = v
            if img_key_value is not None:
                output = io.BytesIO()
                img_key_value[1].save(output, 'PNG')
                files = {}
                for k, v in serializable_data.items():
                    files[k] = (None, json.dumps(v), "application/json")
                files[img_key_value[0]] = (None, output.getvalue(), "image/png")
                return self._do_response(client.put(self._base_url + url,
                            # data=json.dumps(serializable_data),
                            headers={"Content-Type": "multipart/form-data; boundary=+++"},
                            #files={img_key_value[0]: (None, output.getvalue(), "image/png")}))
                            files=files))
            else:
                return self._do_response(client.patch(self._base_url + url,
                                        data=json.dumps(data),
                                    headers={"Content-Type": "application/json"}
                                    )) 
        return None

class IpcRemoteError(InternalServerError):
    """IPC ブローカーが返したエラー応答。class_name と function_name は失敗した要求のもの"""

    def __init__(self, message, class_name='', function_name=''):
        super().__init__(message)
        self.class_name = class_name
        self.function_name = function_name


class IpcProxy(CRUDProxy):
    """IPC ブローカー (ipc://<name>) に繋ぐ (issue #236、docs/spec/ipc-broker.md §5.2)。

    同じマシンの juiz -d --ipc <name> (か conf の brokers: の type_name: ipc) に、ポートを使わずに繋ぐ。
    画像は PNG にせず画素のまま送るので、HTTP より速い。接続は最初の要求で作って使い回す。
    """

    def __init__(self, name=DEFAULT_IPC_NAME, timeout=_ipc.DEFAULT_TIMEOUT,
                 max_frame_bytes=_ipc.DEFAULT_MAX_FRAME_BYTES):
        self._name = name
        self._address = ipc_address(name)
        self._timeout = timeout
        self._max_frame_bytes = max_frame_bytes
        self._lock = threading.Lock()
        self._conn = None
        self._next_id = 1

    def __repr__(self):
        return f'IpcProxy("ipc://{self._name}")'

    def broker_id(self):
        """別 System に渡す ID のブローカーの部分 ('ipc://name')"""
        return f'ipc://{self._name}'

    def is_self_broker(self, broker_type, broker_name):
        """ipc://<name> がこの接続先を指すか (issue #502)"""
        return broker_type == 'ipc' and broker_name == self._name

    def close(self):
        with self._lock:
            self._drop()

    def __enter__(self):
        return self

    def __exit__(self, *exc):
        self.close()

    def _drop(self):
        if self._conn is not None:
            self._conn.close()
            self._conn = None

    def _request(self, method_name, class_name, function_name, map, param):
        param = {k: str(v) for k, v in (param or {}).items()}
        param.update(method_name=method_name, class_name=class_name, function_name=function_name,
                     accessed_broker_name=self._name)
        with self._lock:
            id = self._next_id
            self._next_id += 1
            buffers = _ipc.request_frame(id, param, map).to_buffers()
            # 書き終わる前に失敗したら (繋がらない、相手が閉じていた)、接続を作り直して 1 回だけ送り直す
            if self._conn is not None and self._conn.is_closed():
                self._drop()
            for attempt in range(2):
                if self._conn is None:
                    try:
                        self._conn = _ipc._connect(self._address, self._timeout)
                    except OSError as e:
                        raise IpcError(f'can not connect to ipc://{self._name} ({self._address}): {e}') from e
                try:
                    self._conn.write(buffers)
                    break
                except OSError as e:
                    self._drop()
                    if attempt:
                        raise IpcError(f'sending a request to ipc://{self._name} failed: {e}') from e
            # 書き終わった後の失敗は、サーバーで処理が済んだかわからないので送り直さない。接続は捨てる
            try:
                header, bodies = _ipc.read_frame(self._conn.reader, self._max_frame_bytes)
            except (OSError, EOFError, ValueError, IpcError) as e:
                self._drop()
                raise IpcError(f'receiving a response from ipc://{self._name} failed: {e}') from e
            if header.get('id') != id or header.get('kind') not in ('response', 'error'):
                self._drop()
                raise IpcError(f'ipc://{self._name}: unexpected response '
                               f'(id {header.get("id")}, kind {header.get("kind")} for request {id})')
        if header['kind'] == 'error':
            e = header.get('error') or {}
            raise IpcRemoteError(e.get('message', ''), e.get('class_name', ''), e.get('function_name', ''))
        return _ipc.capsule_from_repr(header.get('result'), bodies)

    def read(self, class_name, function_name, param_dict={}):
        return self._request('read', class_name, function_name, {}, param_dict)

    def delete(self, class_name, function_name, param_dict={}):
        return self._request('delete', class_name, function_name, {}, param_dict)

    def create(self, class_name, function_name, body: dict, param_dict: dict={}):
        # {"__map__": ..., "__param__": ...} の形なら中身を取り出す (HTTP の POST と同じ)
        param = dict(param_dict)
        if isinstance(body, dict) and '__map__' in body:
            param.update(body.get('__param__') or {})
            body = body['__map__']
        return self._request('create', class_name, function_name, body or {}, param)

    def update(self, class_name, function_name, body, param_dict={}, profile=None):
        return self._request('update', class_name, function_name, body or {}, param_dict)


class SystemProxy():

    def __init__(self, base_proxy: CRUDProxy):
        self.crud = base_proxy
        self._processes = None
        self._containers = None
        self._container_processes = None
        pass

    def profile(self, update=False):
        """System の profile (API の system/profile)"""
        return self.crud.read_profile('system')

    def profile_full(self, update=False):
        """古い名前。profile() を使う"""
        _warn_deprecated('SystemProxy.profile_full', 'SystemProxy.profile')
        return self.profile(update)

    def create_process(self, type_name, name, use_memo=True):
        return self.crud.create('process', 'create', {'__manifest__': {
            "type_name": type_name,
            "name": name,
            "use_memo": use_memo}})

    # 実行中に Composite を定義する (issue #171)。定義は conf の composites: / composite_containers: と同じ形の dict

    def create_composite(self, definition: dict):
        """Composite の Factory を登録し、Factory の manifest を返す。

        definition は {'type_name': ..., 'body': {...}} (conf の composites: の 1 件と同じ形)。
        スロット (containers) があれば CompositeContainerProcess の型になる。
        """
        return self.crud.create('composite', 'create', {'__manifest__': definition})

    def composites(self):
        """登録済みの Composite の型名のリスト (名前順)"""
        return self.crud.read('composite', 'list')

    def composite(self, type_name: str):
        """Composite の Factory の manifest (式の木は 'composition')

        'composition' の 'body' は辞書のまま返す。根が match なら {'match': {'on', 'cases', 'default'}}
        (docs/spec/composition.md §8.2)。
        """
        return self.crud.read_profile('composite', {'identifier': type_name})

    def destroy_composite(self, type_name: str):
        """Composite の Factory の登録を外す。インスタンスや、子として使う Composite があればエラー"""
        return self.crud.delete('composite', 'destroy', {'identifier': type_name})

    def create_composite_container(self, definition: dict):
        """CompositeContainer とその上の Process を作り、ContainerProxy を返す。

        definition は {'name': ..., 'namespace': ..., 'slots': {...}, 'processes': [...]}
        (conf の composite_containers: の 1 件と同じ形。namespace は絶対)。
        消すときは destroy_container(ID)。
        """
        profile = self.crud.create('composite_container', 'create', {'__manifest__': definition})
        return ContainerProxy.new(self, profile['identifier'])

    def destroy_container(self, identifier: str):
        """Container (CompositeContainer を含む) を消す"""
        return self.crud.delete('container', 'destroy', {'identifier': identifier})

    # Transformations (issue #370、仕様 docs/spec/transformations.md §13.1)
    # Container・Anchor・Process は ID か名前 (根のネームスペースから解決、'robot1/base0' など)。
    # 位置姿勢は juiz_std.geometry の形の dict ({'position': {x,y,z}, 'orientation': {x,y,z,w}})。
    # juiz_std.geometry.Pose などのオブジェクトも渡せる。戻り値は dict

    def create_anchor(self, name: str, kind: str = 'static', rate: float = None, namespace: str = None):
        """Anchor (kind は 'static' か 'periodic') を作り、ContainerProxy を返す。消すときは destroy_container(ID)"""
        if kind not in ('static', 'periodic'):
            raise ValueError(f"kind must be 'static' or 'periodic', but {kind!r}")
        manifest = {'type_name': f'{kind}_anchor', 'name': name}
        if namespace:
            manifest['namespace'] = namespace
        if rate is not None:
            manifest['rate'] = float(rate)
        profile = self.crud.create('container', 'create', {'__manifest__': manifest})
        return ContainerProxy.new(self, profile['identifier'])

    # System をまたぐ Transform (issue #415、§19)。別 System の Container は、その System の
    # ContainerProxy か、ブローカー付きの ID ('http://host:port/container/map::static_anchor') で渡す。
    # この System はその System に回して答える

    def pose(self, container: str, reference: str):
        """Container の、基準 reference から見た ContainerPose (juiz_std.geometry.PoseStamped の dict)。
        container か reference に別 System の Container を渡してもよい"""
        return self.crud.read('container', 'pose', {'identifier': self._ref(container), 'reference': self._ref(reference)})

    def set_pose(self, container: str, reference: str, pose):
        """Container を基準 reference から見て pose にする (親 → Container の Transform を書き換える)。書いた後の値を返す。
        container に別 System の Container を渡すと、その System で書く (基準はこの System の Container)"""
        return self.crud.update('container', 'set_pose',
                                {'reference': self._ref(reference), 'pose': _to_value(pose)},
                                {'identifier': self._ref(container)})

    def pose_state(self, container: str):
        """Container の PoseState {identifier, system, version, changed, entries: [{anchor, pose, stamp, ...}]} (§19.4)"""
        return self.crud.read('container', 'pose_state', {'identifier': _id_str(container)})

    # Container の 3D モデル (issue #382、docs/spec/container-model.md §6.4)

    def model_info(self, container: str):
        """Container のモデル情報 (juiz_std.model.ContainerModelInfo の dict)。モデルが無ければ None"""
        return self.crud.read('container', 'model_info', {'identifier': _id_str(container)})

    def model(self, container: str):
        """Container のモデルの中身 (bytes)。モデルが無ければ例外 (ContainerHasNoModelError、HTTP では NotFoundError)"""
        return self.crud.read_model(_id_str(container))

    def set_model(self, container: str, data, format: str = None, **options):
        """Container の 3D モデルを実行中に差し替える (issue #389、docs/spec/container-model.md §13.2)。
        data はモデルの中身 (bytes)、format は glb・gltf・stl・sdf・other (省けば file_name の拡張子から)。
        options は scale・origin・up_axis・color・file_name。差し替えた後のモデル情報 (dict) を返す。
        data に None を渡すとモデルを外す (None を返す)"""
        if data is None:
            model = None
        else:
            if isinstance(data, str):
                data = data.encode('utf-8')
            model = {k: _to_value(v) for k, v in options.items() if v is not None}
            if format is not None:
                model['format'] = format
            model['data'] = base64.b64encode(bytes(data)).decode('ascii')
        return self.crud.update('container', 'set_model', {'model': model},
                                {'identifier': self._ref(container)})

    def clear_model(self, container: str):
        """Container の 3D モデルを外す (issue #389)"""
        return self.set_model(container, None)

    def _ref(self, v):
        """別 System の ObjectProxy は、その System へのブローカー付きの ID にする"""
        if isinstance(v, ObjectProxy) and v.system is not None and v.system is not self:
            return v.broker_identifier()
        return _id_str(v)

    def transforms(self):
        """Transform の ID の一覧"""
        return self.crud.read('transform', 'list')

    def transform(self, identifier: str):
        """Transform の profile {identifier, source, destination, transform, stamp}"""
        return self.crud.read_profile('transform', {'identifier': identifier})

    def create_transform(self, source: str, destination: str, translation=None, rotation=None,
                         rate: float = None, timeout: float = None, writers=None):
        """source (親) から destination (子) への Transform を作り、profile を返す。
        translation は {'x','y','z'} か (x, y, z)、rotation は {'x','y','z','w'} か (x, y, z, w)。省略時は 0 と回転なし。

        source に別 System の Container を渡すと System をまたぐ Transform になる (§19)。rate [Hz] は
        その位置を取り込む周期 (既定 10.0)、timeout [秒] は取り込めないとき写しを消すまでの時間 (既定 3.0)。
        destination に別 System の Container を渡すと、その System で作る。
        writers は端点のほかに ContainerProcess の set_transform でこの Transform を書いてよい Container の
        名前か ID の並び (§7.5、#410)"""
        manifest = {'source': self._ref(source), 'destination': self._ref(destination)}
        if translation is not None:
            manifest['translation'] = _vector3(translation)
        if rotation is not None:
            manifest['rotation'] = _quaternion(rotation)
        if rate is not None:
            manifest['rate'] = float(rate)
        if timeout is not None:
            manifest['timeout'] = float(timeout)
        if writers:
            if isinstance(writers, str):
                writers = [writers]
            manifest['writers'] = [self._ref(w) for w in writers]
        return self.crud.create('transform', 'create', {'__manifest__': manifest})

    def update_transform(self, identifier: str, translation=None, rotation=None):
        """Transform の値を変え、profile を返す。None のものは今のまま"""
        body = {}
        if translation is not None:
            body['translation'] = _vector3(translation)
        if rotation is not None:
            body['rotation'] = _quaternion(rotation)
        return self.crud.update('transform', 'update', body, {'identifier': identifier})

    def destroy_transform(self, identifier: str):
        """Transform を消し、消したものの profile を返す"""
        return self.crud.delete('transform', 'destroy', {'identifier': identifier})

    def anchors(self):
        """Anchor の ID の一覧"""
        return self.crud.read('anchor', 'list')

    def update_anchor(self, anchor: str):
        """Anchor の木の ContainerPose を今すぐ更新する。{identifier, stamp} を返す"""
        return self.crud.update('anchor', 'update', {}, {'identifier': _id_str(anchor)})

    def tree(self, anchor: str):
        """Anchor の木 {identifier, pose, transform?, children: [...]} の入れ子"""
        return self.crud.read('transformations', 'tree', {'anchor': _id_str(anchor)})

    def pose_listeners(self):
        """Pose 通知の ID の一覧"""
        return self.crud.read('pose_listener', 'list')

    def pose_listener(self, identifier: str):
        """Pose 通知の profile {identifier, container, process, arg, reference, on_update, initial}"""
        return self.crud.read_profile('pose_listener', {'identifier': identifier})

    def create_pose_listener(self, container: str, process: str, arg: str = None,
                             reference: str = None, on_update: bool = False,
                             initial: bool = False):
        """「Container の Pose が書かれたら Process を呼ぶ」を登録し、profile を返す。
        initial=True なら登録したときに今の値で 1 回呼ぶ (値を計算できなければ呼ばない)"""
        manifest = {'container': _id_str(container), 'process': _id_str(process), 'on_update': bool(on_update)}
        if initial:
            manifest['initial'] = True
        if arg is not None:
            manifest['arg'] = arg
        if reference is not None:
            manifest['reference'] = _id_str(reference)
        return self.crud.create('pose_listener', 'create', {'__manifest__': manifest})

    def destroy_pose_listener(self, identifier: str):
        """Pose 通知の登録を外し、外したものの profile を返す"""
        return self.crud.delete('pose_listener', 'destroy', {'identifier': identifier})
        
    def _list(self, class_name, namespace=None):
        # namespace を渡すと、そのネームスペースとその下だけを返す (list API の namespace クエリ)
        params = {} if namespace is None else {'namespace': namespace}
        return [to_identifier(i, class_name) for i in self.crud.read(class_name, 'list', params)]

    def processes(self, namespace=None):
        self._processes = [ProcessProxy.new(self, pid) for pid in self._list('process', namespace)]
        return self._processes.copy()

    def process(self, id, namespace=None):
        """Process を名前か ID で探す (issue #502)。見つからなければ None。

        id は名前 ('inc0')、ネームスペースを含めた名前 ('robot1/inc0')、ID
        ('core://core/process/inc0::increment'、'http://127.0.0.1:8000/process/inc0::increment' など)、
        ProcessProxy のどれでもよい。名前の探し方は ProcessProxy(name) と同じ
        (ルートを優先し、複数のネームスペースにあれば AmbiguousNameError)。
        ID のブローカー部分は、core:// か、この System を指していれば (ホスト名の書き方は問わない) 同じとみなす。
        """
        return _find_object(self, self.processes(), 'process', id, namespace)
        
    def containers(self, update=False, namespace=None):
        self._containers = [ContainerProxy.new(self, cid) for cid in self._list('container', namespace)]
        return self._containers

    def container(self, id, namespace=None):
        """Container を名前か ID で探す (issue #502)。見つからなければ None。
        受け付ける形は process(id) と同じ"""
        return _find_object(self, self.containers(), 'container', id, namespace)
    
    def container_processes(self, update=False, namespace=None):
        if namespace is not None:
            return [ContainerProcessProxy(self, p) for p in self._list('container_process', namespace)]
        if self._container_processes is None or update:
            self._container_processes = [ContainerProcessProxy(self, p) for p in self._list('container_process')]
        return self._container_processes

    
def _id_str(v):
    """ObjectProxy・IdentifierStruct・dict の ID は文字列にする。名前の文字列はそのまま"""
    if isinstance(v, ObjectProxy):
        return v.identifier()
    if isinstance(v, IdentifierStruct):
        return v.to_id()
    if isinstance(v, dict):
        return to_identifier(v)
    return v


_LOOPBACK_HOSTS = ('localhost', '127.0.0.1', '::1')


def _split_host_port(broker_name):
    """'host:port' を (host, port) に分ける。'[::1]:8000' も扱う。ポートが無ければ None"""
    if broker_name.startswith('['):
        host, _, rest = broker_name[1:].partition(']')
        return host, (rest[1:] if rest.startswith(':') else None)
    host, sep, port = broker_name.rpartition(':')
    return (host, port) if sep else (broker_name, None)


def _same_broker(system, s: 'IdentifierStruct', o: 'IdentifierStruct'):
    """s のブローカー部分が、一覧の要素 o と同じ System を指すか"""
    if s.broker_type == 'core':
        return True
    if (s.broker_type, s.broker_name) == (o.broker_type, o.broker_name):
        return True
    is_self = getattr(system.crud, 'is_self_broker', None)
    return bool(is_self and is_self(s.broker_type, s.broker_name))


def _find_object(system, objs, class_name, id, namespace=None):
    """objs (ObjectProxy の並び) から名前か ID で探す (issue #502)。見つからなければ None"""
    if isinstance(id, ObjectProxy) or isinstance(id, IdentifierStruct) or isinstance(id, dict):
        id = _id_str(id)
    if not isinstance(id, str):
        raise TypeError(f'invalid {class_name} identifier: {id!r}')
    if _IDENTIFIER_REGEX.match(id) is None:
        return _find_by_name(objs, id, namespace)
    s = IdentifierStruct.fromIdentifier(id)
    if s.class_name != class_name:
        return None
    for o in objs:
        # 完全に同じなら、ブローカー部分を比べるまでもない
        if o.identifier() == id:
            return o
        os = IdentifierStruct.fromIdentifier(o.identifier())
        if ((os.namespace, os.name, os.type_name) == (s.namespace, s.name, s.type_name)
                and _same_broker(system, s, os)):
            return o
    return None


def _vector3(v):
    if isinstance(v, (list, tuple)):
        x, y, z = v
        return {'x': float(x), 'y': float(y), 'z': float(z)}
    return _to_value(v)


def _quaternion(v):
    if isinstance(v, (list, tuple)):
        x, y, z, w = v
        return {'x': float(x), 'y': float(y), 'z': float(z), 'w': float(w)}
    return _to_value(v)


def connect(address: str):
    """'ipc://<name>' か 'http://<host>:<port>' に繋ぐ SystemProxy を返す (issue #236)。

    名前 ('mobile_sim'・'robot1/mobile_sim'・'name://mobile_sim?type=http') を渡すと、
    この機械の名前の一覧で引いたブローカーに繋ぐ (docs/spec/naming.md §9.4、issue #618)"""
    from .. import naming as _naming
    if _naming.is_name(address):
        address = _naming.resolve_name(address)
    m = re.match(r'^(ipc|http)://([^/:]*)(?::(\d+))?/?$', address)
    if m is None:
        raise ValueError(f"invalid address '{address}'. Use 'ipc://<name>' or 'http://<host>:<port>'")
    protocol, host, port = m.groups()
    if protocol == 'ipc':
        if port is not None:
            raise ValueError(f"ipc address must not have a port ('{address}')")
        return SystemProxy(IpcProxy(host or DEFAULT_IPC_NAME))
    return SystemProxy(HttpProxy(host or 'localhost', int(port) if port else 8000))


def _connect_system(host, port, protocol, ipc):
    """(SystemProxy, エラーメッセージ用の接続先) を返す"""
    if protocol == 'name':
        # 名前で指す (docs/spec/naming.md §9.4)。host に登録名を書く
        from .. import naming as _naming
        url = _naming.resolve_name(host)
        return connect(url), url
    if ipc is not None or protocol == 'ipc':
        name = ipc if ipc is not None else (host or DEFAULT_IPC_NAME)
        return SystemProxy(IpcProxy(name)), f'ipc://{name}'
    if protocol == 'http':
        return SystemProxy(HttpProxy(host, port)), f'http://{host}:{port}'
    raise ValueError(f"unknown protocol '{protocol}'. Use 'http', 'ipc' or 'name'")


class ObjectProxy(object):
    
    def __init__(self, system_proxy, class_name, identifier):
        self.system = system_proxy
        self._id = identifier
        self._cn = class_name
        self._profile = None
        self._name = id_to_name(identifier) if identifier is not None else None
        self._namespace = None
        self._type_name = None
        
    def profile(self, update=False):
        """このオブジェクトの profile (API の <class>/profile)。一度読んだら覚えておき、update=True で読み直す"""
        if self._profile is None or update:
            self._profile = self.system.crud.read_profile(self._cn, {'identifier': self._id})
        return self._profile

    def profile_full(self, update=False):
        """古い名前。profile() を使う"""
        _warn_deprecated('profile_full', 'profile')
        return self.profile(update)

    def identifier(self, update=False):
        return self._id

    def broker_identifier(self):
        """別 System に渡すときの ID。core の ID はこの System へのブローカー付きの ID にする (issue #415)"""
        prefix = 'core://core/'
        if self._id is not None and self._id.startswith(prefix) and hasattr(self.system.crud, 'broker_id'):
            return self.system.crud.broker_id() + '/' + self._id[len(prefix):]
        return self._id
    
    def name(self):
        if self._name is None:
            self._name = id_to_name(self._id)
        return self._name
    
    def namespace(self):
        """ネームスペース (ルートなら空文字列)"""
        if self._namespace is None:
            self._namespace = id_to_namespace(self._id)
        return self._namespace

    def full_name(self):
        """ネームスペースを含めた名前 (<namespace>/<name>)"""
        return join_namespace(self.namespace(), self.name())

    def type_name(self):
        if self._type_name is None:
            self._type_name = id_to_type_name(self._id)
        return self._type_name
        

    def destroy(self):
        return self._system_proxy.delete('/api/' + self._class_name + '/destroy?identifier=' + self._identifier)

def _find_by_name(objs, name, namespace=None):
    """名前で探す。

    - namespace を渡すと、そのネームスペースの name だけを探す ('/' か '' でルート)。
    - name が 'robot1/inc0' のように / を含めば、ネームスペースを含めた名前として探す。
    - どちらでもなければ、ルートの name を優先し、無ければネームスペースを問わず探す。
      複数のネームスペースに同じ名前があれば AmbiguousNameError。
    見つからなければ None。
    """
    if namespace is not None or '/' in name:
        ns = (namespace or '').strip('/')
        full_name = join_namespace(ns, name).lstrip('/')
        return next((o for o in objs if o.full_name() == full_name), None)
    found = [o for o in objs if o.name() == name]
    root = [o for o in found if o.namespace() == '']
    if root:
        return root[0]
    if len(found) > 1:
        raise AmbiguousNameError(
            f'"{name}" exists in several namespaces: {sorted(o.full_name() for o in found)}. '
            'Pass namespace= or a name like "<namespace>/<name>".')
    return found[0] if found else None


class ProcessProxy(ObjectProxy):
    def __init__(self, name, host=None, port=None, protocol='http', namespace=None, ipc=None):
        """名前で Process を探す。HTTP なら ProcessProxy(name, host, port)、
        IPC なら ProcessProxy(name, ipc='<IPC ブローカーの名前>') (issue #236)"""
        if protocol is None and ipc is None:
            super().__init__(None, 'process', None)
            self._name = name
        else:
            system, address = _connect_system(host, port, protocol, ipc)
            super().__init__(system, 'process', None)
            self._name = None
            p = _find_by_name(self.system.processes(), name, namespace)
            if p is not None:
                self._id = p.identifier()
                return
            raise NotFoundError(f'process "{join_namespace(namespace or "", name)}" not found in {address}')
            
    def __repr__(self):
        return f'ProcessProxy("{self.identifier()}")'
    
    @classmethod
    def new(cls, system_proxy, identifier):
        p = ProcessProxy(None, None, None, protocol=None)
        p.system = system_proxy
        p._id = identifier
        return p
    
    def call(self, *args, **kwargs):
        prof = self.profile()
        if len(args) == 1:
            arg_prof = prof['arguments']
            body = {
                arg_prof[0]['name']: _to_value(args[0])
            }
        elif 'body' in kwargs.keys():
            body = kwargs['body']
        else:
            body = {}
            args_prof = prof['arguments']
            # 画像はそのまま渡す (HTTP は multipart、IPC は生バイトで送る)。
            # 以前は画像以外を JSON の文字列にしていたので、HTTP で引数が 2 つ以上あると文字列で届いていた
            for a, a_prof in zip(args, args_prof):
                body[a_prof['name']] = _to_value(a)
            for k, v in kwargs.items():
                body[k] = _to_value(v)
        return self.system.crud.update(self._cn, 'call', body, {'identifier': self._id}, profile=self._profile)
    
    def __call__(self, *args, **kwargs):
        return self.call(*args, **kwargs)

    def call_partial(self, body=None, **kwargs):
        """一部の引数だけを名前で渡して呼び出す。渡さなかった引数は p_apply・push 済みの値
        (無ければ既定値) を使う。p_apply 済みの値は書き換えず、結果は下流へ流れない (issue #83)"""
        return _call_partial(self, body, kwargs, self.profile())

    def execute(self):
        return self.system.crud.update(self._cn, 'execute', {}, {'identifier': self._id})
    
    def p_apply(self, arg_name: str, value: dict): 
        return self.system.crud.update(self._cn, 'p_apply', {'arg_name': arg_name, 'value': _to_value(value)}, {'identifier': self._id})


def _call_partial(proxy, body, kwargs, profile):
    """一部の引数だけで呼び出す (issue #83)。省いた引数は p_apply・push 済みの値か既定値で補われる"""
    if body is None:
        body = {}
    else:
        body = {k: _to_value(v) for k, v in body.items()}
    for k, v in kwargs.items():
        body[k] = _to_value(v)
    return proxy.system.crud.update(proxy._cn, 'call_partial', body, {'identifier': proxy._id}, profile=profile)

class ContainerProxy(ObjectProxy):
        
    def __init__(self, name, host=None, port=None, protocol='http', namespace=None, ipc=None):
        """名前 (か型名) で Container を探す。IPC なら ContainerProxy(name, ipc='<IPC ブローカーの名前>')"""
        if protocol is None and ipc is None:
            super().__init__(None, 'container', None)
            self._name = name
        else:
            system, address = _connect_system(host, port, protocol, ipc)
            super().__init__(system, 'container', None)
            self._name = None
            cs = self.system.containers()
            # 名前で探し、見つからなければ従来どおり型名で探す
            c = _find_by_name(cs, name, namespace)
            if c is not None:
                self._id = c.identifier()
                return
            if namespace is None:
                for c in cs:
                    if c.type_name() == name:
                        self._id = c.identifier()
                        return
            raise NotFoundError(f'container "{join_namespace(namespace or "", name)}" not found in {address}')
                
    @classmethod
    def new(cls, system_proxy, identifier):
        p = ContainerProxy(None, None, None, protocol=None)
        p.system = system_proxy
        p._id = identifier
        return p
    
    def __repr__(self):
        return f'ContainerProxy("{self.identifier()}")'
    
    def pose(self, reference: str):
        """基準 reference から見たこの Container の ContainerPose (PoseStamped の dict、issue #370)。
        reference は別 System の ContainerProxy でもよい (その System に回して読む、issue #415)"""
        return self.system.pose(self.identifier(), reference)

    def pose_state(self):
        """この Container の PoseState (§19.4、issue #415)"""
        return self.system.pose_state(self.identifier())

    def set_pose(self, reference: str, pose):
        """この Container を基準 reference から見て pose にする (issue #370)"""
        return self.system.set_pose(self.identifier(), reference, pose)

    def model_info(self):
        """この Container のモデル情報 (dict、issue #382)。モデルが無ければ None"""
        return self.system.model_info(self.identifier())

    def model(self):
        """この Container のモデルの中身 (bytes、issue #382)。info の sha256 で中身を確かめるには
        hashlib.sha256(data).hexdigest() と model_info()['sha256'] を比べる"""
        return self.system.model(self.identifier())

    def set_model(self, data, format: str = None, **options):
        """この Container の 3D モデルを差し替える (bytes、issue #389)。差し替えた後のモデル情報を返す"""
        return self.system.set_model(self.identifier(), data, format, **options)

    def clear_model(self):
        """この Container の 3D モデルを外す (issue #389)"""
        return self.system.clear_model(self.identifier())

    def processes(self):
        # Container の profile の processes は空のことがあるので、
        # container_process/list からこの Container に属するものを選ぶ
        # ContainerProcess は所属 Container と同じネームスペースに置かれる
        ps = self.system.crud.read('container_process', 'list')
        return [ContainerProcessProxy(self.system, to_identifier(p, 'container_process'))
                for p in ps
                if isinstance(p, dict) and p.get('container_name') == self.name()
                and (p.get('namespace') or '') == self.namespace()]
        
    def process(self, id):
        """この Container の ContainerProcess を名前か ID で探す (issue #502)。見つからなければ None"""
        ps = self.processes()
        if isinstance(id, str) and _IDENTIFIER_REGEX.match(id) is None:
            # ContainerProcess の名前は Container の中で一意なので、ネームスペースは見ない
            return next((p for p in ps if p.name() == id), None)
        return _find_object(self.system, ps, 'container_process', id)
    
    def __getattr__(self, name):
        # search process by name:
        ps = self.processes()
        for p in ps:
            if p.type_name() == name:
                return p
        for p in ps:
            if p.name()  == name:
                return p
        raise AttributeError(self, name)
    

class ContainerProcessProxy(ObjectProxy):
    def __init__(self, system_proxy, identifier):
        super().__init__(system_proxy, 'container_process', identifier)    

    def __repr__(self):
        return f'ContainerProcess("{self.identifier()}")'

    def call(self, *args, **kwargs):
        prof = self.profile()
        if len(args) == 1:
            arg_prof = prof['arguments']
            body = {
                arg_prof[0]['name']: _to_value(args[0])
            }
            #body = args[0]
        elif 'body' in kwargs.keys():
            body = kwargs['body']
        else:
            body = {}
            args_prof = prof['arguments']
            # 画像はそのまま渡す (HTTP は multipart、IPC は生バイトで送る)。
            # 以前は画像以外を JSON の文字列にしていたので、HTTP で引数が 2 つ以上あると文字列で届いていた
            for a, a_prof in zip(args, args_prof):
                body[a_prof['name']] = _to_value(a)
            for k, v in kwargs.items():
                body[k] = _to_value(v)
            #body = kwargs
        return self.system.crud.update(self._cn, 'call', body, {'identifier': self._id}, profile=self.profile())

    def __call__(self, *args, **kwargs):
        return self.call(*args, **kwargs)

    def call_partial(self, body=None, **kwargs):
        """一部の引数だけを名前で渡して呼び出す。渡さなかった引数は p_apply・push 済みの値
        (無ければ既定値) を使う。p_apply 済みの値は書き換えず、結果は下流へ流れない (issue #83)"""
        return _call_partial(self, body, kwargs, self.profile())
    
    def execute(self):
        return self.system.crud.update(self._cn, 'execute', {}, {'identifier': self._id}, profile=self._profile)

    def p_apply(self, arg_name: str, value: dict): 
        return self.system.crud.update(self._cn, 'p_apply', {'arg_name': arg_name, 'value': _to_value(value)}, {'identifier': self._id})


class IdentifierStruct(object):

    def __init__(self, broker_type, broker_name, class_name, type_name, name, namespace=''):
        self.broker_type = broker_type
        self.broker_name = broker_name
        self.class_name = class_name
        self.type_name = type_name
        self.namespace = namespace
        self.name = name

    @classmethod
    def fromIdentifier(cls, id):
        m = _IDENTIFIER_REGEX.match(id)
        if m is None:
            raise ValueError(f'invalid identifier: {id!r}')
        broker_type, broker_name, class_name, full_name, type_name = m.groups()
        namespace, name = split_namespace(full_name)
        return IdentifierStruct(broker_type, broker_name, class_name, type_name, name, namespace)

    def full_name(self):
        """ネームスペースを含めた名前 (<namespace>/<name>)"""
        return join_namespace(self.namespace, self.name)

    def to_id(self):
        return f'{self.broker_type}://{self.broker_name}/{self.class_name}/{self.full_name()}::{self.type_name}'

    def __repr__(self):
        return f'IdentifierStruct(broker_type="{self.broker_type}",broker_name="{self.broker_name}",class_name="{self.class_name}",type_name="{self.type_name}",namespace="{self.namespace}",name="{self.name}")'


# <broker_type>://<broker_name>/<class>/<namespace>/<name>::<type> (juiz_sdk の OBJECT_IDENTIFIER_REGEX と同じ)。
# ネームスペースは / 区切りの階層で、空ならルート (<class>/<name>)。
# ContainerProcess の型名は "型:所属 Container 名" なので、型名には : が入る。
_IDENTIFIER_REGEX = re.compile(r'^(.+?)://(.+?)/(.+?)/(.+?)::(.+?)$')


def split_namespace(path: str):
    """'robot1/arm/inc0' を ('robot1/arm', 'inc0') に分ける。/ が無ければネームスペースは空 (ルート)。"""
    namespace, sep, name = path.rpartition('/')
    return (namespace, name) if sep else ('', path)


def join_namespace(namespace: str, name: str):
    """ネームスペースと名前をつなぐ。ネームスペースが空なら名前だけ。"""
    return f'{namespace}/{name}' if namespace else name


def is_in_namespace(namespace: str, filter: str):
    """namespace が filter と同じか、その下 (<filter>/...) にあれば True。filter が空か '/' ならすべて True。"""
    filter = filter[1:] if filter.startswith('/') else filter
    return (not filter
            or namespace == filter
            or namespace.startswith(filter + '/'))


def to_identifier(value, class_name=None):
    """list API の各要素を識別子の文字列にする。

    /api/process/list などは各要素を
    {"broker_type_name": ..., "broker_name": ..., "class_name": ..., "namespace": ..., "name": ..., "type_name": ...}
    のオブジェクトで返すので、broker_type_name://broker_name/class_name/namespace/name::type_name に組み立てる
    (namespace が空ならルートで、/namespace は付かない)。文字列ならそのまま返す。
    """
    if isinstance(value, str):
        return value
    if isinstance(value, dict):
        if isinstance(value.get('identifier'), str):
            return value['identifier']
        broker_type = value.get('broker_type_name') or 'core'
        broker_name = value.get('broker_name') or 'core'
        cn = value.get('class_name') or class_name
        full_name = join_namespace(value.get('namespace') or '', value['name'])
        return f"{broker_type}://{broker_name}/{cn}/{full_name}::{value['type_name']}"
    raise TypeError(f'invalid identifier: {value!r}')


def _parse(id):
    return IdentifierStruct.fromIdentifier(to_identifier(id))


def id_to_name(id: str):
    """ID からネームスペースを含まない短い名前を取り出す"""
    return _parse(id).name


def id_to_namespace(id: str):
    """ID からネームスペースを取り出す (ルートなら空文字列)"""
    return _parse(id).namespace


def id_to_full_name(id: str):
    """ID からネームスペースを含めた名前 (<namespace>/<name>) を取り出す"""
    return _parse(id).full_name()


def id_to_type_name(id: str):
    return _parse(id).type_name

if __name__ == '__main__':
    i = 'core://core/process/robot1/hoge_process_name0::hoge_process'
    print(id_to_namespace(i), id_to_name(i))
