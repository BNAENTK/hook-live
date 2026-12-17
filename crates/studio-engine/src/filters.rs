//! 필터의 이름 바꾸기, 복사·붙여넣기, 설정 화면의 단추, 기본값으로 되돌리기.
//!
//! 필터를 걸고 떼고 순서를 바꾸는 일은 `items` 에 있다. 장면도 소스이므로 장면의 uuid 를 넘기면
//! 장면에 건 필터를 똑같이 다룬다.

use anyhow::{anyhow, bail};

use crate::items::{filters_of, find_filter, source_by_uuid};
use crate::raw::{cs, obs, Source};
use crate::{props, Engine};

/// 복사해 둔 필터. 소스는 uuid 로만 기억한다(참조를 들고 있으면 지운 소스가 살아남는다).
pub(crate) struct FilterClip {
    source: String,
    /// 필터 하나만 복사했으면 그 필터. 없으면 그 소스의 필터 전부.
    filter: Option<String>,
}

impl Engine {
    /// 필터의 이름을 바꾼다. 한 소스 안에서 필터 이름은 겹칠 수 없다.
    pub fn rename_filter(&mut self, uuid: &str, filter: &str, name: &str) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let target = find_filter(&source, filter)?;
        let name = name.trim();
        if name.is_empty() {
            bail!("이름을 적어 주세요.");
        }
        if target.name() == name {
            return Ok(());
        }
        if filters_of(&source).iter().any(|f| f.ptr() != target.ptr() && f.name() == name) {
            bail!("이 소스에 같은 이름의 필터가 이미 있습니다.");
        }
        target.set_name(name);
        Ok(())
    }

    /// 필터 설정 화면의 단추를 누른다(소스의 단추와 같은 방식).
    pub fn click_filter_button(&mut self, uuid: &str, filter: &str, name: &str) -> anyhow::Result<props::PropsDto> {
        let filter = find_filter(&source_by_uuid(uuid)?, filter)?;
        props::click(&filter, name)?;
        Ok(props::describe(&filter))
    }

    /// 소스의 설정을 모두 기본값으로 되돌린다(OBS 속성 창의 "기본값").
    pub fn reset_source(&mut self, uuid: &str) -> anyhow::Result<props::PropsDto> {
        let source = source_by_uuid(uuid)?;
        unsafe { obs::obs_source_reset_settings(source.ptr(), std::ptr::null_mut()) };
        Ok(props::describe(&source))
    }

    /// 필터의 설정을 모두 기본값으로 되돌린다.
    pub fn reset_filter(&mut self, uuid: &str, filter: &str) -> anyhow::Result<props::PropsDto> {
        let filter = find_filter(&source_by_uuid(uuid)?, filter)?;
        unsafe { obs::obs_source_reset_settings(filter.ptr(), std::ptr::null_mut()) };
        Ok(props::describe(&filter))
    }

    /// 소스의 필터를 복사해 둔다. `filter` 가 있으면 그 하나만, 없으면 전부.
    pub fn copy_filters(&mut self, uuid: &str, filter: Option<&str>) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        match filter {
            Some(one) => {
                find_filter(&source, one)?;
            }
            None if filters_of(&source).is_empty() => bail!("이 소스에는 복사할 필터가 없습니다."),
            None => {}
        }
        self.edits.filter_clip = Some(FilterClip { source: source.uuid(), filter: filter.map(str::to_string) });
        Ok(())
    }

    /// 복사해 둔 필터를 `uuid` 소스(장면도 된다)에 붙인다. 붙은 필터 수를 돌려준다.
    /// 그 소스에 걸 수 없는 종류(예: 소리 없는 소스에 소리 필터)는 libobs 가 건너뛴다.
    pub fn paste_filters(&mut self, uuid: &str) -> anyhow::Result<usize> {
        let Some(clip) = &self.edits.filter_clip else {
            bail!("복사해 둔 필터가 없습니다.");
        };
        let target = source_by_uuid(uuid)?;
        let from = Source::by_uuid(&clip.source).ok_or_else(|| anyhow!("필터를 복사한 소스가 지워졌습니다."))?;
        let before = filters_of(&target).len();
        match &clip.filter {
            Some(one) => {
                let filter = find_filter(&from, one).map_err(|_| anyhow!("복사해 둔 필터가 지워졌습니다."))?;
                // 필터를 새로 만드는 일이라 다른 소스를 만들 때처럼 UI 스레드에서 한다.
                crate::ui::run_sync(|| unsafe { obs::obs_source_copy_single_filter(target.ptr(), filter.ptr()) });
            }
            None => {
                if from.ptr() == target.ptr() {
                    bail!("같은 소스에는 붙여 넣을 수 없습니다. 필터 하나를 복사하면 같은 소스에도 붙습니다.");
                }
                crate::ui::run_sync(|| unsafe { obs::obs_source_copy_filters(target.ptr(), from.ptr()) });
            }
        }
        let added = filters_of(&target).len().saturating_sub(before);
        if added == 0 {
            bail!("이 소스에는 걸 수 없는 필터입니다.");
        }
        Ok(added)
    }

    /// 필터를 목록의 `index` 번째(위에서부터)로 옮긴다.
    pub fn set_filter_index(&mut self, uuid: &str, filter: &str, index: usize) -> anyhow::Result<()> {
        let source = source_by_uuid(uuid)?;
        let list = filters_of(&source);
        let target = find_filter(&source, filter)?;
        let Some(from) = list.iter().position(|f| f.ptr() == target.ptr()) else {
            return Ok(());
        };
        let to = index.min(list.len().saturating_sub(1));
        // 목록에서 한 칸 위·아래로 옮기는 호출을 되풀이한다. 목록의 순서와 libobs 안의 순서가 어느
        // 방향인지에 기대지 않으려는 것이다.
        let (movement, steps) = if to < from {
            (obs::obs_order_movement_OBS_ORDER_MOVE_UP, from - to)
        } else {
            (obs::obs_order_movement_OBS_ORDER_MOVE_DOWN, to - from)
        };
        for _ in 0..steps {
            unsafe { obs::obs_source_filter_set_order(source.ptr(), target.ptr(), movement) };
        }
        Ok(())
    }

    /// 소스에 같은 이름의 필터가 있는지. 화면이 이름을 미리 확인할 때 쓴다.
    pub fn has_filter_named(&self, uuid: &str, name: &str) -> anyhow::Result<bool> {
        let source = source_by_uuid(uuid)?;
        unsafe {
            let found = obs::obs_source_get_filter_by_name(source.ptr(), cs(name).as_ptr());
            if found.is_null() {
                Ok(false)
            } else {
                obs::obs_source_release(found);
                Ok(true)
            }
        }
    }
}
