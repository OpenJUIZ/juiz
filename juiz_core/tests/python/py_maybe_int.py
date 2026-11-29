# 条件付きデータフロー Step 2 (issue #646) のテスト用。基本型の省略可能な戻り値 (typing.Optional の書き方)
from typing import Optional

from juiz import juiz_process


@juiz_process
def py_maybe_int(x: int = 0) -> Optional[int]:
    return None if x < 0 else x * 10
