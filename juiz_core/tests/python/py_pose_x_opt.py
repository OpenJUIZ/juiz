# 条件付きデータフロー Step 2 (issue #646) のテスト用。省略可能な引数は None を受け取る
from juiz import juiz_process
from robot.geometry import Pose2D


@juiz_process
def py_pose_x_opt(pose: Pose2D | None = None) -> float:
    if pose is None:
        return -100.0
    assert isinstance(pose, Pose2D), type(pose)
    return pose.position.x
