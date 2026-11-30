# Python の Component のレコードの union (datatype.md §3.5・§11.1、条件付きデータフロー Step 5.3 #702)。
# 型は bindings/pyjuiz/test/gen の robot.nav (juiz_idl/test_package/idl/nav.jidl から生成) を使う。
# C++ の cpp_typed_component の cpp_decide・cpp_act と同じ振る舞い (テストは datatype/union_lang.rs)
from juiz import juiz_process
from robot.geometry import Point2D, Pose2D
from robot.nav import Action, Hold, Relocalize


@juiz_process
def py_decide(distance: float = 0.0) -> Action | None:
    """distance が 1 未満なら None (値なし)、5 未満なら Hold、それ以上なら Relocalize"""
    if distance < 1.0:
        return None
    if distance < 5.0:
        return Hold(reason="near")
    return Relocalize(hint=Pose2D(position=Point2D(x=distance, y=0.0)))


@juiz_process
def py_act(action: Action) -> str:
    """枝の名前と中身 (Hold の reason、Relocalize の hint.frame) を文字列で返す"""
    if isinstance(action, Hold):
        return "Hold:" + action.reason
    return "Relocalize:" + action.hint.frame
