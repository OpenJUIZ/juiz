# Python の Component の `T | None` (条件付きデータフロー Step 4、issue #648)。
# Component の manifest の型参照も、Process と同じく Rust の側で指紋を埋める。
# このファイルは option の pythonpath (プラグインのディレクトリからの相対) で robot.geometry を読む
from juiz import juiz_container, juiz_container_process, juiz_process
from robot.geometry import Point2D, Pose2D


class PyNoneHolder:
    def __init__(self):
        self.last = None


@juiz_container
def py_none_holder() -> PyNoneHolder:
    return PyNoneHolder()


@juiz_container_process(container_type="py_none_holder")
def py_none_holder_far(holder, x: float = 0.0, correction: Pose2D | None = None) -> Pose2D | None:
    """x が 1 未満なら None (値なし)"""
    holder.last = correction
    if x < 1.0:
        return None
    return Pose2D(position=Point2D(x=x, y=0.0))


@juiz_process
def py_none_comp_x(pose: Pose2D | None = None) -> float:
    return -1.0 if pose is None else pose.position.x
