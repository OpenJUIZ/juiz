# 条件付きデータフロー Step 2 (issue #646) のテスト用。x が負なら None (値なし) を返す
from juiz import juiz_process
from robot.geometry import Point2D, Pose2D


@juiz_process
def py_maybe_pose(x: float = 0.0) -> Pose2D | None:
    if x < 0:
        return None
    return Pose2D(position=Point2D(x=x, y=0.0))
