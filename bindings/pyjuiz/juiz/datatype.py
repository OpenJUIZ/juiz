"""juiz のデータ型の Python 側 (仕様 docs/spec/datatype.md §11・§20、issue #194)

juiz-idl の Python 出力 (`juiz-idl -g python`) が作る dataclass / enum.Enum は、このモジュールを使って
辞書 (仕様 §4 の表し方) との変換と型参照 (仕様 §6 の {name, fingerprint, avro}) を持つ。

- 変換器 (Converter) は型ごとに `to_value(x)` (Python の値 → 辞書の値) と `from_value(v)` (辞書の値 → Python の値) を持つ。
  `from_value` は Rust の `juiz_types::read_value` と同じ規則で読む (足りないフィールドは既定値、型にないキーは無視、
  列挙の知らない記号は既定値)。合わなければ ValueDoesNotMatchTypeError。
- 生成した型は `__juiz_type__` (型参照の dict) を持つ。`is_juiz_type` で見分ける。
- `typed_call` は生成した client stub が使う。引数を辞書にして Process を呼び、戻り値を型で読む。
"""

import base64
import binascii
import dataclasses
import enum
import json
import math

__all__ = [
    'ValueDoesNotMatchTypeError', 'NO_DEFAULT', 'OMIT',
    'Null', 'Boolean', 'Int', 'Long', 'Float', 'Double', 'String', 'Bytes', 'Any', 'Image',
    'Array', 'Map', 'Optional', 'Record', 'Enum', 'Union',
    'define_record', 'define_enum', 'define_union', 'union_info', 'is_juiz_type', 'type_schema', 'converter_of', 'coerce',
    'optional_inner', 'optional_type_schema', 'primitive_type_schema',
    'to_value', 'record_to_value', 'record_from_value', 'enum_from_value', 'field_default', 'typed_call',
]


class ValueDoesNotMatchTypeError(TypeError):
    """辞書の値が型に合わない (Rust の ValueDoesNotMatchTypeError と同じ、仕様 §8)"""

    def __init__(self, type_name, path, reason):
        self.type_name = type_name
        self.path = path
        self.reason = reason
        super().__init__(f"value does not match type {type_name} at '{path}': {reason}")


class _Sentinel:
    def __init__(self, name):
        self._name = name

    def __repr__(self):
        return self._name


NO_DEFAULT = _Sentinel('NO_DEFAULT')
"""フィールドに既定値がないこと"""

OMIT = _Sentinel('OMIT')
"""client stub で引数を渡さないこと (呼ばれる側の既定値を使う)"""


def _describe(v):
    try:
        return json.dumps(v, ensure_ascii=False)
    except (TypeError, ValueError):
        return f'{type(v).__name__} object'


class Converter:
    """1 つの型の変換器。name は表示名 (仕様 §5.2)"""
    name = '?'

    def to_value(self, x, path=''):
        raise NotImplementedError

    def from_value(self, v, path=''):
        raise NotImplementedError

    def _mismatch(self, path, reason):
        return ValueDoesNotMatchTypeError(self.name, path or self.name, reason)

    def _expect(self, path, what, v):
        return self._mismatch(path, f'expected {what}, found {_describe(v)}')

    def __repr__(self):
        return f'<juiz type {self.name}>'


class _Null(Converter):
    name = 'null'

    def to_value(self, x, path=''):
        if x is not None:
            raise self._expect(path, 'None', x)
        return None

    def from_value(self, v, path=''):
        if v is not None:
            raise self._expect(path, 'null', v)
        return None


class _Boolean(Converter):
    name = 'boolean'

    def to_value(self, x, path=''):
        return self.from_value(x, path)

    def from_value(self, v, path=''):
        if not isinstance(v, bool):
            raise self._expect(path, 'a boolean', v)
        return v


class _Integer(Converter):
    def __init__(self, name, bits):
        self.name = name
        self._min = -(1 << (bits - 1))
        self._max = (1 << (bits - 1)) - 1

    def to_value(self, x, path=''):
        return self.from_value(x, path)

    def from_value(self, v, path=''):
        # bool は int の派生だが整数としては受け付けない。1.0 のような小数も受け付けない (仕様 §4)
        if isinstance(v, bool) or not isinstance(v, int):
            raise self._expect(path, 'an integer', v)
        if v < self._min or v > self._max:
            raise self._mismatch(path, f'{v} is out of the range of {self.name}')
        return v


# 非有限の浮動小数点数の辞書での表し方 (仕様 §4、#683)
_NON_FINITE_STRINGS = {'NaN': math.nan, 'Infinity': math.inf, '-Infinity': -math.inf}


def float_to_value(x):
    """float を辞書の表し方にする。NaN は 'NaN'、±無限大は 'Infinity' / '-Infinity' (仕様 §4)"""
    if math.isnan(x):
        return 'NaN'
    if math.isinf(x):
        return 'Infinity' if x > 0 else '-Infinity'
    return x


class _Floating(Converter):
    def __init__(self, name, limit):
        self.name = name
        self._limit = limit

    def to_value(self, x, path=''):
        return float_to_value(self.from_value(x, path))

    def from_value(self, v, path=''):
        if isinstance(v, str) and v in _NON_FINITE_STRINGS:
            return _NON_FINITE_STRINGS[v]
        if isinstance(v, bool) or not isinstance(v, (int, float)):
            raise self._expect(path, 'a number (or "NaN", "Infinity", "-Infinity")', v)
        v = float(v)
        if self._limit is not None and abs(v) > self._limit and not math.isinf(v):
            raise self._mismatch(path, f'{v} is out of the range of {self.name}')
        return v


class _String(Converter):
    name = 'string'

    def to_value(self, x, path=''):
        return self.from_value(x, path)

    def from_value(self, v, path=''):
        if not isinstance(v, str):
            raise self._expect(path, 'a string', v)
        return v


class _Bytes(Converter):
    """bytes は辞書では base64 (パディングあり) の文字列 (仕様 §4)"""
    name = 'bytes'

    def to_value(self, x, path=''):
        if not isinstance(x, (bytes, bytearray, memoryview)):
            raise self._expect(path, 'bytes', x)
        return base64.b64encode(bytes(x)).decode('ascii')

    def from_value(self, v, path=''):
        if isinstance(v, (bytes, bytearray)):
            return bytes(v)
        if not isinstance(v, str):
            raise self._expect(path, 'a base64 string', v)
        try:
            return base64.b64decode(v, validate=True)
        except (binascii.Error, ValueError) as e:
            raise self._mismatch(path, f'bytes must be a base64 string ({e})')


class _Any(Converter):
    """any は検査しない。生成した型の値が入っていれば辞書にする"""
    name = 'any'

    def to_value(self, x, path=''):
        return to_value(x)

    def from_value(self, v, path=''):
        return v


class _Image(Converter):
    """image は PIL.Image.Image のまま渡す (辞書には入らない、仕様 §3.3)"""
    name = 'image'

    def to_value(self, x, path=''):
        return x

    def from_value(self, v, path=''):
        return v


Null = _Null()
Boolean = _Boolean()
Int = _Integer('int', 32)
Long = _Integer('long', 64)
Float = _Floating('float', 3.4028234663852886e+38)
Double = _Floating('double', None)
String = _String()
Bytes = _Bytes()
Any = _Any()
Image = _Image()


class Array(Converter):
    def __init__(self, items: Converter):
        self.items = items
        self.name = f'array<{items.name}>'

    def to_value(self, x, path=''):
        if not isinstance(x, (list, tuple)):
            raise self._expect(path, 'a list', x)
        return [self.items.to_value(e, f'{path}[{i}]') for i, e in enumerate(x)]

    def from_value(self, v, path=''):
        if not isinstance(v, (list, tuple)):
            raise self._expect(path, 'an array', v)
        return [self.items.from_value(e, f'{path}[{i}]') for i, e in enumerate(v)]


class Map(Converter):
    def __init__(self, values: Converter):
        self.values = values
        self.name = f'map<{values.name}>'

    def to_value(self, x, path=''):
        if not isinstance(x, dict):
            raise self._expect(path, 'a dict', x)
        return {self._key(k, path): self.values.to_value(e, f'{path}.{k}') for k, e in x.items()}

    def from_value(self, v, path=''):
        if not isinstance(v, dict):
            raise self._expect(path, 'an object', v)
        return {self._key(k, path): self.values.from_value(e, f'{path}.{k}') for k, e in v.items()}

    def _key(self, k, path):
        if not isinstance(k, str):
            raise self._mismatch(path, f'map keys must be strings, found {_describe(k)}')
        return k


class Optional(Converter):
    def __init__(self, inner: Converter):
        self.inner = inner
        self.name = f'{inner.name}?'

    def to_value(self, x, path=''):
        return None if x is None else self.inner.to_value(x, path)

    def from_value(self, v, path=''):
        return None if v is None else self.inner.from_value(v, path)


class _Named(Converter):
    """record・enum。生成したクラスは後で定義されることがあるので、クラスを返す関数で受け取る"""

    def __init__(self, cls_fn):
        self._cls_fn = cls_fn
        self._cls = None

    @property
    def cls(self):
        if self._cls is None:
            self._cls = self._cls_fn() if not isinstance(self._cls_fn, type) else self._cls_fn
        return self._cls

    @property
    def name(self):
        return self.cls.__juiz_type__['name']

    def to_value(self, x, path=''):
        return coerce(self.cls, x, path).to_value()

    def from_value(self, v, path=''):
        return coerce(self.cls, v, path)


class Record(_Named):
    pass


class Enum(_Named):
    pass


class _UnionInfo:
    """生成したレコードの union (`Action = Relocalize | Hold`) の情報 (仕様 §3.5・§11.1)

    - name: 生成コードの型の名前 (`Action`)
    - schema: null を除いた union の型参照 {name, fingerprint, avro}
    - optional_schema: null を含む union (`Action | None`) の型参照。宣言に書いた null の位置を守る
    - branches: (枝のクラス, 完全名, 別名の完全名の列) の列 (宣言の順)
    """

    def __init__(self, name, schema, optional_schema, branches):
        self.name = name
        self.schema = schema
        self.optional_schema = optional_schema
        self.branches = branches
        self.classes = tuple(b[0] for b in branches)

    def branch_of_key(self, key):
        """鍵 (完全名か別名) の枝 (クラス, 完全名)。なければ None"""
        for cls, full_name, aliases in self.branches:
            if key == full_name or key in aliases:
                return cls, full_name
        return None

    def branch_of_value(self, x):
        """値 x (生成したレコードの値) の枝 (クラス, 完全名)。なければ None"""
        for cls, full_name, _ in self.branches:
            if isinstance(x, cls):
                return cls, full_name
        named = _juiz_name_of(x)
        if named is not None:
            # 同じ完全名の別のクラス (別の場所に生成したもの) の値
            for cls, full_name, _ in self.branches:
                if named[0] == full_name:
                    return cls, full_name
        return None


# 枝のクラスの並び → _UnionInfo
_UNIONS = {}


def _union_args(t):
    """`A | B` / `typing.Union[A, B]` なら引数の列を、そうでなければ None"""
    import types
    import typing
    origin = typing.get_origin(t)
    if origin is typing.Union or (hasattr(types, 'UnionType') and isinstance(t, types.UnionType)):
        return typing.get_args(t)
    return None


def define_union(alias, *, name, schema: dict, optional_schema: dict, aliases=None):
    """生成したレコードの union (`Action = Relocalize | Hold`) を登録する。

    aliases は 枝の完全名 → 別名の完全名の列 (読むときに鍵として受け付ける、仕様 §4)
    """
    classes = _union_args(alias)
    if classes is None or len(classes) < 2 or not all(is_juiz_type(c) for c in classes):
        raise TypeError(f'{alias!r} is not a union of types generated by juiz-idl')
    aliases = aliases or {}
    branches = []
    for c in classes:
        full_name = c.__juiz_type__['name']
        branches.append((c, full_name, tuple(aliases.get(full_name, ()))))
    _UNIONS[tuple(classes)] = _UnionInfo(name, schema, optional_schema, branches)
    return alias


def union_info(t):
    """型注釈 t がレコードの union (`Action`、`Action | None`) なら (_UnionInfo, null を含むか) を、
    そうでなければ None を返す。枝の並びが登録したもの (juiz-idl が生成したもの) と同じでなければ TypeError"""
    args = _union_args(t)
    if args is None:
        return None
    classes = tuple(a for a in args if a is not type(None))
    if len(classes) < 2:
        return None
    info = _UNIONS.get(classes)
    if info is None:
        names = ' | '.join(getattr(c, '__name__', repr(c)) for c in classes)
        raise TypeError(
            f'{names} is not a union of records generated by juiz-idl '
            '(declare it in a .jidl, e.g. union Action { A, B };, and use the generated name)')
    return info, len(classes) != len(args)


class Union(Converter):
    """レコードの union。辞書では完全名を鍵にした 1 鍵のオブジェクト、null の枝は null (仕様 §4)。

    alias_fn は生成した union (`Relocalize | Hold`) を返す関数。Python の値は枝のレコードの値 (と None)
    """

    def __init__(self, alias_fn, nullable=False):
        self._alias_fn = alias_fn
        self._info = None
        self.nullable = nullable

    @property
    def info(self):
        if self._info is None:
            info = union_info(self._alias_fn())
            if info is None:
                raise TypeError(f'{self._alias_fn()!r} is not a union of records')
            self._info = info[0]
        return self._info

    @property
    def name(self):
        schema = self.info.optional_schema if self.nullable else self.info.schema
        return schema['name']

    def to_value(self, x, path=''):
        if x is None:
            if self.nullable:
                return None
            raise self._expect(path, f'a record of {self.name}', x)
        branch = self.info.branch_of_value(x)
        if branch is None:
            # 辞書 (包んだもの) なら読んでから書き直す
            return self.to_value(self.from_value(x, path), path)
        cls, full_name = branch
        return {full_name: coerce(cls, x, path).to_value()}

    def from_value(self, v, path=''):
        if v is None:
            if self.nullable:
                return None
            raise self._mismatch(path, 'null is not a branch of this union')
        branch = self.info.branch_of_value(v)
        if branch is not None:
            return coerce(branch[0], v, path)
        named = _juiz_name_of(v)
        if named is not None:
            raise self._mismatch(path, f"'{named[0]}' is not a record of the union")
        if not isinstance(v, dict) or len(v) != 1:
            raise self._expect(path, 'an object with one key (the full name of a record of the union)', v)
        key, inner = next(iter(v.items()))
        branch = self.info.branch_of_key(key)
        if branch is None:
            raise self._mismatch(path, f"'{key}' is not a record of the union")
        cls, full_name = branch
        return cls.from_value(inner, f'{path}.{full_name}' if path else full_name)


def is_juiz_type(t) -> bool:
    """juiz-idl が生成した型 (record の dataclass か enum.Enum) なら True"""
    return isinstance(t, type) and isinstance(getattr(t, '__dict__', {}).get('__juiz_type__'), dict)


def type_schema(t) -> dict:
    """生成した型の型参照 {name, fingerprint, avro} (仕様 §6) の写し"""
    if not is_juiz_type(t):
        raise TypeError(f'{t!r} is not a type generated by juiz-idl')
    return json.loads(json.dumps(t.__juiz_type__))


_OPTIONAL_PRIMITIVE_AVRO = {int: 'long', float: 'double', bool: 'boolean', str: 'string'}


def optional_inner(t):
    """`T | None` / `typing.Optional[T]` なら T を、そうでなければ None を返す (仕様 §11)"""
    import types
    import typing
    origin = typing.get_origin(t)
    if origin is not typing.Union and not (hasattr(types, 'UnionType') and isinstance(t, types.UnionType)):
        return None
    args = [a for a in typing.get_args(t) if a is not type(None)]
    if len(args) != 1 or len(typing.get_args(t)) != 2:
        return None
    return args[0]


def primitive_type_schema(t):
    """int・float・bool・str なら型参照 {avro} を、そうでなければ None を返す。

    `T | None` と同じく int は long、float は double。指紋と表示名は Rust の側 (Python プラグインが manifest を
    読むとき) で avro から埋める
    """
    if isinstance(t, type) and t in _OPTIONAL_PRIMITIVE_AVRO:
        return {'avro': _OPTIONAL_PRIMITIVE_AVRO[t]}
    return None


def optional_type_schema(inner) -> dict:
    """`inner?` の型参照。inner は juiz-idl が生成した型か int・float・bool・str。

    指紋と表示名は Rust の側 (Python プラグインが manifest を読むとき) で avro から埋める
    (docs/spec/conditional-dataflow.md §8)
    """
    if is_juiz_type(inner):
        inner_avro = inner.__juiz_type__['avro']
    elif inner in _OPTIONAL_PRIMITIVE_AVRO:
        inner_avro = _OPTIONAL_PRIMITIVE_AVRO[inner]
    else:
        raise TypeError(f'{inner!r} | None is not supported (use a type generated by juiz-idl, int, float, bool or str)')
    return {'avro': ['null', json.loads(json.dumps(inner_avro))]}


def converter_of(t) -> Converter:
    """生成した型の変換器"""
    if isinstance(t, Converter):
        return t
    if is_juiz_type(t):
        return Enum(t) if issubclass(t, enum.Enum) else Record(t)
    raise TypeError(f'{t!r} is not a type generated by juiz-idl')


def _juiz_name_of(x):
    t = type(x)
    if is_juiz_type(t):
        return t.__juiz_type__['name'], t.__juiz_type__['fingerprint']
    return None


def coerce(cls, v, path=''):
    """生成した型 cls の値にする。

    - すでに cls の値ならそのまま (Python 同士ではネイティブ値のまま渡る、遅延評価 L1)
    - 同じ完全名・指紋の別のクラス (別の場所に生成したもの) の値や、ほかの生成した型の値は、辞書にしてから読む
    - 辞書 (やほかの言語・ブローカーから届いた値) は仕様 §4 の規則で読む
    """
    if isinstance(v, cls):
        return v
    if _juiz_name_of(v) is not None:
        v = v.to_value()
    return cls.from_value(v, path)


def to_value(x):
    """生成した型の値を辞書にする。リスト・辞書の中も見る。それ以外はそのまま"""
    if _juiz_name_of(x) is not None:
        return x.to_value()
    if isinstance(x, list):
        return [to_value(e) for e in x]
    if isinstance(x, tuple):
        return [to_value(e) for e in x]
    if isinstance(x, dict):
        return {k: to_value(e) for k, e in x.items()}
    return x


@dataclasses.dataclass
class _Field:
    name: str        # 辞書のキー (スキーマのフィールド名)
    attr: str        # Python の属性名 (キーワードなら末尾に _)
    converter: Converter
    default: object  # 辞書の表し方の既定値。なければ NO_DEFAULT


def define_record(cls, *, schema: dict, fields):
    """生成した record の dataclass に型の情報を付ける。fields は (キー, 属性名, 変換器, 既定値) の列を返す関数"""
    cls.__juiz_type__ = schema
    cls.__juiz_fields_fn__ = fields
    cls.__juiz_fields__ = None
    return cls


def define_enum(cls, *, schema: dict, default=None):
    """生成した enum.Enum に型の情報を付ける。default は既定の記号 (なければ None)"""
    cls.__juiz_type__ = schema
    cls.__juiz_default__ = default
    return cls


def _fields(cls):
    fs = cls.__dict__.get('__juiz_fields__')
    if fs is None:
        fs = [_Field(*f) for f in cls.__juiz_fields_fn__()]
        cls.__juiz_fields__ = fs
    return fs


def field_default(cls, attr):
    """フィールドの既定値を Python の値にする (dataclass の default_factory が使う)"""
    for f in _fields(cls):
        if f.attr == attr:
            return f.converter.from_value(json.loads(json.dumps(f.default)), f'{cls.__juiz_type__["name"]}.{f.name}')
    raise AttributeError(attr)


def record_to_value(obj) -> dict:
    """record の値を辞書にする。すべてのフィールドを出す (仕様 §4)"""
    cls = type(obj)
    name = cls.__juiz_type__['name']
    return {f.name: f.converter.to_value(getattr(obj, f.attr), f'{name}.{f.name}') for f in _fields(cls)}


def record_from_value(cls, value, path=''):
    """辞書を record として読む。足りないフィールドは既定値、型にないキーは無視 (仕様 §4)"""
    name = cls.__juiz_type__['name']
    path = path or name
    if isinstance(value, cls):
        return value
    if not isinstance(value, dict):
        raise ValueDoesNotMatchTypeError(name, path, f'expected an object, found {_describe(value)}')
    kwargs = {}
    for f in _fields(cls):
        fpath = f'{path}.{f.name}'
        if f.name in value:
            kwargs[f.attr] = f.converter.from_value(value[f.name], fpath)
        elif f.default is NO_DEFAULT:
            raise ValueDoesNotMatchTypeError(name, fpath, f"field '{f.name}' is missing and has no default")
        else:
            kwargs[f.attr] = f.converter.from_value(json.loads(json.dumps(f.default)), fpath)
    return cls(**kwargs)


def enum_from_value(cls, value, path=''):
    """記号の文字列を列挙として読む。知らない記号は既定値があれば既定値 (仕様 §4)"""
    name = cls.__juiz_type__['name']
    path = path or name
    if isinstance(value, cls):
        return value
    if not isinstance(value, str):
        raise ValueDoesNotMatchTypeError(name, path, f'expected a symbol string, found {_describe(value)}')
    for m in cls:
        if m.value == value:
            return m
    default = cls.__dict__.get('__juiz_default__')
    if default is not None:
        return enum_from_value(cls, default, path)
    raise ValueDoesNotMatchTypeError(name, path, f"'{value}' is not a symbol of {name}")


def typed_call(proxy, arguments, returns: Converter):
    """client stub から Process を呼ぶ。

    arguments は (引数名, 値, 変換器) の列。値が OMIT の引数は渡さない (呼ばれる側の既定値を使う)。
    proxy は juiz.proxy の ProcessProxy か ContainerProcessProxy。戻り値は returns で読む。
    """
    # 画像はそのまま渡す。HTTP の multipart で画像以外を JSON の文字列にするのは proxy が受け持つ (issue #236)
    body = {}
    for name, value, converter in arguments:
        if value is OMIT:
            continue
        body[name] = converter.to_value(value, name)
    result = proxy.call(body=body)
    return returns.from_value(result)

