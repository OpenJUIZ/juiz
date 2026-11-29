# 条件付きデータフロー Step 2 (issue #646) のテスト用。省略可能でない引数 (null で呼ばれるとエラー)
from juiz import juiz_process
from robot.geometry import Pose2D


@juiz_process
def py_pose_x(pose: Pose2D) -> float:
    assert isinstance(pose, Pose2D), type(pose)
    return pose.position.x
